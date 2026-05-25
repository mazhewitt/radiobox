## Context

The orchestrator (Rust, `crates/radiobox-orchestrator/`) already has a mature skill-routing surface: skills declare a `claim` function over the parsed utterance, the registry tries them in priority order, the first match wins, and unclaimed utterances fall through to the aggregator. `SpotifySkill` (`crates/radiobox-orchestrator/src/skills/spotify.rs`) and `TimerSkill` (`crates/radiobox-orchestrator/src/skills/timer.rs`) are the closest precedents — both regex-claimed, both register a `match_regex` helper, both expose a parameterised action.

The Pi runs in a single fixed household; the orchestrator is on the same LAN as both the Shelly relays (kitchen) and the Hue Bridge (balcony). The Spotify token storage pattern (`config.rs:99-104` and `bin/spotify_auth.rs`) is the established template for "device API needs a long-lived credential the orchestrator persists to disk" — Hue's app_key fits the same mould.

Live Piper TTS is already wired for parameterised confirmations (weather, variable-duration timer responses); the canned-confirm short-circuit path exists for fixed-string confirmations (see `project_followup_canned_confirm_shortcircuit` memory). For this change, the user has chosen live Piper specifically because the `{zone × state}` space grows with each future zone and the per-zone WAV bake cost would scale faster than the latency cost of live synthesis (which is not on a critical path — the bulb has already flipped).

## Goals / Non-Goals

**Goals:**

- Ship a `control_lights` skill that handles four MVP utterances ("kitchen lights on/off", "balcony lights on/off") plus their natural aliases ("the kitchen", "outside", etc.).
- Make zone configuration declarative (YAML) so adding a new zone is config-only on the orchestrator side (plus the per-vendor pairing step for new Hue bridges, if any).
- Preserve the existing skill-routing invariants: regex claim + aggregator-tool-as-fallback + picker-corpus rows, mirroring the Spotify pattern.
- Keep the implementation Rust-only inside the orchestrator crate. No new container, no new service, no new VPN routing.

**Non-Goals:**

- Dimming, brightness percent, colour temperature, colour, scenes. Trait stays at `set(on: bool)` for MVP; growing it is a future change with its own design call.
- State queries ("are the kitchen lights on"). Query-on-demand is straightforward but adds a second skill verb and a second confirmation template surface; defer.
- Multi-room disambiguation ("turn off all the lights") and default-zone semantics ("turn off the lights" with no zone named). Both require deciding what "the room I'm in" means in a single-Pi household, and the answer changes once we add zones outside the kitchen. Defer to v2 when the question gets harder.
- Sub-zone addressing within the kitchen ("kitchen ceiling off", "kitchen under-counter on"). The data model accommodates it (each Shelly device is independently addressable in YAML), but exposing the two sub-zones as their own routable zones is a v2 concern.
- Home Assistant or any abstraction layer above the direct vendor APIs. Single household, two vendors, direct calls — adding HA would double the failure surface for zero functional gain.
- Shelly Cloud or Hue Remote integration. Both are explicitly rejected (see Decisions).

## Decisions

### Skill organisation: a module, not a single file

`crates/radiobox-orchestrator/src/skills/control_lights/` as a directory module, mirroring `playback_control/` and `maths/`:

- `mod.rs` — public `ControlLightsSkill` struct, `Skill` trait impl, `claim` + `match_regex`, picker / aggregator registration entries.
- `zone.rs` — the `LightZone` trait and the public zone-resolution helper.
- `shelly.rs` — `ShellyZone` backend (multi-device fan-out, Gen2 RPC).
- `hue.rs` — `HueZone` backend (single grouped_light call, app_key + TLS handling).
- `config.rs` — zone + alias parsing from the orchestrator config surface.

The single-file approach used by `now_playing.rs` etc. would be cramped given two vendor backends; the module shape matches how `playback_control` factored a related-but-distinct set of verbs.

### Trait stays minimal: `LightZone::set(on: bool)`

```rust
#[async_trait]
trait LightZone: Send + Sync {
    fn name(&self) -> &str;                    // canonical zone name for speech
    async fn set(&self, on: bool) -> Result<ZoneOutcome>;
}

enum ZoneOutcome {
    Ok,                                         // ≥1 device succeeded
    AllFailed { errors: Vec<DeviceError> },     // 0 succeeded
}
```

Two implementations:

- `ShellyZone { name: String, devices: Vec<ShellyDevice>, http: Arc<reqwest::Client> }` where `ShellyDevice { ip: IpAddr, channel: u8 }`. `set` fans out N concurrent `GET /relay/<channel>?turn=on|off` calls (the Gen1 endpoint shape — the deployed kitchen relays are SHSW-1, fw 1.14.0, confirmed by recce 2026-05-25) via `futures::future::join_all` and folds the results into a `ZoneOutcome`. Gen2 `/rpc/Switch.Set` is out of scope for this change; a future zone needing Gen2 can extend the backend then.
- `HueZone { name: String, bridge_ip: IpAddr, group_id: String, app_key: String, http: Arc<reqwest::Client> }`. The `group_id` is **discovered at startup**, not configured — see "Hue group-name discovery" below. `set` issues one `PUT /clip/v2/resource/grouped_light/<id>`. Hue's group call returns success at the group level even when constituent bulbs are unreachable — the orchestrator surfaces that as `Ok` and lets the user notice the dead bulb visually.

**Alternative considered:** richer trait like `set(state: LightState)` where `LightState` is an enum of `On | Off | Brightness(u8) | Scene(String) | ColorTemp(u16)`. Rejected for MVP — the abstraction would be the intersection of what Shelly relays and Hue can do, which is just on/off anyway. Growing the trait when v2 needs it is a one-file change.

### Regex shape: deliberately narrow, picker covers the rest

The claim regex is the intersection of three case-insensitive, word-bounded conditions:

1. `\b(lights?|lamp)\b`
2. `\b(on|off)\b`
3. A zone name or alias (built dynamically from the config, joined with `|` and word-bounded)

All three required. If any is absent, no claim — fall through.

**Alternative considered:** broader regex (e.g. just zone + state, no `lights` token). Rejected because "kitchen on" is too generic — could plausibly be "kitchen [TV] on" once more skills exist. The `lights|lamp` token is what scopes the claim to this skill cleanly.

**Alternative considered:** LLM extraction over a tools list. Rejected per `project_spotify_disambiguation` reasoning — the utterance space is tiny and enumerable, regex is faster, cheaper, and more debuggable.

The skill is **also** registered as a picker option and as an aggregator tool, per `feedback_picker_as_overlay_not_replacement` and `feedback_add_play_spotify_to_aggregator`. The picker catches degraded-ASR rephrasings; the aggregator catches everything else. The regex is the fast path, not the only path.

### Local LAN only, no Shelly Cloud, no Hue Remote

The orchestrator's HTTP client for Shelly and Hue calls is the **default** reqwest client — **not** the gluetun-routed BBC client. These calls go to LAN addresses (`192.168.2.x`) and must take the orchestrator's normal egress, which on the Pi is the LAN. Routing them via gluetun would either fail (UK-VPN exit can't reach local IPs depending on routing) or work but be slower.

**Alternative considered:** Shelly Cloud (OAuth, push command from Shelly's servers to device). Rejected: gratuitous internet round-trip to talk to a relay 10m away, plus a third-party SaaS dependency for what should be the most reliable command in the household (lights work even when the internet is down).

**Alternative considered:** Hue Remote API (same shape — call Hue's cloud, they forward to bridge). Rejected for the same reasons; the local Bridge REST API is well-documented, fast, and zero-dependency.

### Hue group-name discovery: the Bridge is the source of truth for names

Hue zones are configured by **name** — the same name the user typed into the Hue app for a room ("Balcony") or zone. The orchestrator resolves these names to `grouped_light` UUIDs at startup by querying `/clip/v2/resource/room` and `/clip/v2/resource/zone`, and walking from each room/zone to the `grouped_light` UUID via the `services` array on the room/zone resource.

The resolved name → UUID map is cached to disk at `/var/lib/radiobox/hue-groups.json` (overridable via `RADIOBOX_HUE_GROUPS_CACHE_PATH`). On subsequent startup:

- Bridge reachable → refresh the cache from the live Bridge response.
- Bridge unreachable + cache present → load the cache, log a warning, start anyway.
- Bridge unreachable + no cache → fail startup with a clear error.

This matches the resilience shape we want: a flaky Bridge at boot doesn't break the orchestrator if it's been booted successfully before; a misconfigured fresh deploy fails loud.

**Alternative considered:** auto-discover ALL Hue groups as voice zones (no Hue config in YAML at all). Rejected because (a) spoken aliases — "outside" → "balcony" — still need explicit configuration somewhere, (b) the claim regex is alias-driven so building it from "whatever's currently on the bridge" introduces invisible action-at-a-distance, and (c) household-management groupings (a "Test" room) shouldn't accidentally become voice surfaces.

**Alternative considered:** require the group UUID in YAML. Rejected because (a) UUIDs are opaque and the user has to discover them anyway via API spelunking, and (b) renaming a room in the Hue app should not require re-deploying the orchestrator — name-based binding is more durable across UX changes the user makes.

Shelly stays explicit-IP-per-zone for now. Shelly Gen2 devices have a `device.name` field on `/rpc/Shelly.GetDeviceInfo`, but the Shelly side has no central registry equivalent to the Hue Bridge, and zone-to-device mapping (1 zone = N relays) doesn't align with the per-device naming the user might set on individual relays. Asymmetry between the two backends is fine — it reflects how the vendors actually model their devices.

### Hue app_key persistence mirrors the Spotify token pattern

- Path: `/var/lib/radiobox/hue-app-key.json`, overridable via `RADIOBOX_HUE_APP_KEY_PATH`.
- File content: `{"app_key": "...", "bridge_ip": "192.168.x.y"}`.
- File permissions: readable by the orchestrator process user.
- Mounted into the orchestrator container the same way the Spotify token file is mounted (Quadlet `Volume=` directive in the orchestrator unit template).

The pairing tool (`crates/radiobox-orchestrator/src/bin/hue_pair.rs`, invoked via `make pair-hue`) discovers or accepts a bridge IP, prompts the user with a 30-second countdown, polls `POST /api` until the bridge confirms the link button was pressed, then writes the JSON file. Differs from Spotify auth in one meaningful way: the user must be physically at the bridge during the 30-second window, so the CLI prompt is explicit about "go press the button now".

**Alternative considered:** environment variable for the app_key. Rejected because rotating it would mean editing Quadlet units and restarting; a file is cleaner and matches the existing pattern.

### Confirmation is live Piper, not canned

Decided in the proposal discussion. The orchestrator submits `"{zone} lights {state}"` (or `"{zone} lights aren't responding"`) to the existing Piper service; the resulting WAV is dispatched via the satellite the same way other live-TTS responses are.

The device command (Shelly POST / Hue PUT) and the TTS request run concurrently — the device call is **not** awaited before kicking off synthesis, and the spoken confirmation is **not** awaited before returning. This matters because Piper has a cold-start jitter; the bulb-flip latency budget (≤500 ms) must be unaffected by it.

**Alternative considered:** pre-baked WAVs per `{zone × state}`. Rejected because the zone set will grow ("all the lights eventually"), making the bake step a real deploy cost, and because nothing is gated on TTS arrival time — there's no latency budget to defend.

**Alternative considered:** silent ack (bulb is the confirmation). Rejected because the user explicitly raised the study-from-kitchen scenario where the user can't see the controlled zone. Spoken confirmation also implicitly acknowledges the *parsed intent* (so "study" vs "kitchen" mishearings are obvious).

### Picker corpus rows are part of this change

Add to `picker_aug.csv` (synthetic phrasings now permitted per `feedback_picker_corpus_actual_family_phrasings`):

- "turn the kitchen lights on" / "off"
- "kitchen lights" → routed to picker even without state (the picker will then prompt)
- "lights on in the kitchen"
- "turn the balcony lights on" / "off"
- "balcony on" / "balcony off"

The corpus rows are the safety net for ASR-degraded turns the regex misses (e.g. ASR drops the `lights` token and emits "kitchen on"). They are intentionally not redundant with the regex.

### Routing precedence: `ControlLightsSkill` registered before BBC and Spotify

`SpotifySkill` claims `\b(spotify|album|track|artist|playlist)\b`; `BbcSkill` has its own claim. Neither would currently mis-claim a lights utterance, but the defensive ordering (lights skill earlier in the registry) protects against future regex broadening on the music side.

## Risks / Trade-offs

- **[Hue bulb dead in a group, group call still returns OK]** → Mitigation: out-of-scope for MVP (matches the Shelly partial-success policy). Logged at orchestrator INFO with the per-light state Hue returns in the response body, so ops has a trail when "the balcony lights look weird" reports come in.
- **[Shelly device IP changes after a router reboot]** → Mitigation: the Shelly relays are already in production for app-based control; they have DHCP reservations (or the user knows to set them). Document the assumption in the proposal; if it bites, the fix is a static-IP or mDNS-discovery follow-up.
- **[Hue bridge firmware update revokes the app_key]** → Mitigation: the orchestrator surfaces 401 from the bridge as a `HueZone` failure, which speaks the failure template. Ops re-runs `make pair-hue`. Documented in the README created with the pairing tool.
- **[Piper cold-start makes the spoken ack arrive seconds after the bulb flips, looking broken in the study-from-kitchen case]** → Mitigation: Piper is exercised by other skills frequently enough that fully-cold is rare; if it bites in practice, the existing canned-confirm short-circuit infra is available as an opt-in for specific high-frequency utterances.
- **[Regex broadens later and starts mis-claiming legitimate non-lights utterances]** → Mitigation: the three-condition AND (lights-token + state-token + zone-token) is narrow by construction; broadening any one of them is a deliberate change requiring a new spec scenario.
- **[Adding sub-zones in v2 forces a config migration]** → Mitigation: chosen YAML shape (a zone is `{name, backend, devices: [...]}`) already accommodates per-device IDs that can be promoted to their own zones. v2 splits one zone into N without touching the trait or the skill.
- **[TLS to Hue bridge uses a self-signed cert, so we skip cert validation]** → Mitigation: scoped to a dedicated reqwest client used ONLY for Hue calls. Not a global cert-skip. Documented in the Hue backend module.

## Open Questions

- ~~Shelly Gen confirmation.~~ **Resolved 2026-05-25:** recce confirmed both kitchen relays are Gen1 (`SHSW-1`, fw 1.14.0, 1 relay each). Backend pinned to Gen1 `GET /relay/<n>?turn=on|off`; Gen2 RPC is out of scope for this change.
- **Existing app_key migration.** The user has a prior `shelly-hue-control` Node service that already paired with the Hue Bridge; the `bridge-user` value in its `node-persist` store IS a valid app_key. Reusing it avoids re-pairing (and avoids polluting the bridge's user list — capped ~63). The pairing tool should accept a `--import-existing <path>` flag (or a manual `--app-key <value>` flag) that skips the link-button flow and writes the supplied app_key directly. Decide during §5.
- **Where to put the zone-name canonicalisation.** When the user says "outside" (alias for `balcony`), the spoken confirmation says `"balcony lights off"`. This needs the alias → canonical name lookup in the same place as the regex match. Probably lives in `zone.rs` as a `resolve(utterance: &str) -> Option<ZoneRef>` returning the canonical name. Implementation detail — flagging only because it's the kind of thing that's annoying to refactor once the regex helper is split from the alias resolver.
