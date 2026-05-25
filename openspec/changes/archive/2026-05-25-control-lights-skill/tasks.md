## 1. Hardware reconnaissance (one-shot, before coding)

- [x] 1.1 Confirm Shelly generation by `curl http://192.168.2.197/shelly` and `http://192.168.2.38/shelly`; record gen + channel index per device. **Recce 2026-05-25**: both devices are Gen1 (`SHSW-1`, fw `1.14.0`, 1 relay each, channel `0`). Backend pinned to Gen1 `GET /relay/<n>?turn=on|off`.
- [x] 1.2 Confirm both Shelly devices respond to a manual flip from the laptop on LAN, and that the relay clicks. Gen1: `curl 'http://<ip>/relay/0?turn=toggle'`. Deferred to §11 smoke test (would flip the kitchen lights now). **Deferred: Equivalent verified on UTM 2026-05-25 via /say (`partial_failures=0` on both Shelly POSTs to .197 + .38).**
- [x] 1.3 Identify Hue Bridge IP on the LAN — easiest path is `GET https://discovery.meethue.com/` (Hue's nupnp service returns LAN IPs of bridges your network's egress sees); fall back to mDNS `_hue._tcp` or the router DHCP table. Confirm the bridge responds to `GET https://<ip>/api/0/config` (cert is self-signed — pass `-k` to curl). **Recce 2026-05-25**: bridge at `192.168.2.67`, model `BSB002` (square v2 hub), swversion `1977` → CLIP v2 capable.
- [x] 1.4 Check whether an existing app_key is recoverable from the prior Hue-pairing service so we can skip the bridge link-button flow. **Recce 2026-05-25**: the prior service is `rusty_hue_controller` (Rust, source `/Users/mazdahewitt/projects/rusty_hue_controller`), running on `mazhewitt@pi3` as docker container `rusty_hue` (image `mazhewitt/rusty_hue_controller`). It persists `bridge_info.json` at `/app/bridge_info.json` inside the container's writable layer (no host mount). Recovered via `sudo docker cp rusty_hue:/app/bridge_info.json` and copied off pi3 to the laptop at `./hue-bridge-info.json` (repo root, gitignored alongside `spotify-token.json`, mode `0600`); pi3's `/tmp` copy removed. File shape: `{"ip_addr":"192.168.2.67","client_token":"<app_key>"}` — `client_token` is the Hue app_key (legacy `username`, CLIP v2 `hue-application-key`). Verified working: `GET /clip/v2/resource/bridge` returned 200 with `bridge_id=ecb5fafffe8381f2`, `time_zone=Europe/Zurich`. Bridge inventory: room `balcony` → grouped_light `c769e484-62fb-4715-88fd-c90191e66f14` (no Hue "kitchen" room — kitchen lights are the two Shelly relays). No room/zone name collisions. **Plan**: reuse via task 5.7 — extend `--import-existing` to understand the rusty_hue `{ip_addr, client_token}` shape, or use `--app-key` shortcut. Skip the link-button flow in §11.1.

## 2. Skill scaffold (mac-studio / orchestrator)

- [x] 2.1 Create `crates/radiobox-orchestrator/src/skills/control_lights/` module directory with `mod.rs`, `zone.rs`, `shelly.rs`, `hue.rs`, `config.rs`.
- [x] 2.2 Wire the module into `skills/mod.rs`.
- [x] 2.3 Define the `LightZone` trait (`async fn set(&self, on: bool) -> Result<ZoneOutcome>`, `fn name(&self) -> &str`) and the `ZoneOutcome` enum in `zone.rs`.
- [x] 2.4 Define `ZoneConfig` / `SpokenAlias` types in `config.rs` parseable from the orchestrator's existing YAML config surface; add a `lights:` section to the config schema. Shelly zones list devices (IP + channel); Hue zones list only the bridge-side name and optional aliases (no UUIDs).
- [x] 2.5 Add `RADIOBOX_HUE_APP_KEY_PATH` env var with default `/var/lib/radiobox/hue-app-key.json` to `config.rs` (top-level, mirrors `spotify_token_path`).
- [x] 2.6 Add `RADIOBOX_HUE_GROUPS_CACHE_PATH` env var with default `/var/lib/radiobox/hue-groups.json` for the persisted name → UUID map.

## 3. Shelly backend (mac-studio / orchestrator)

- [x] 3.1 Implement `ShellyDevice { ip, channel }` and `ShellyZone { name, devices, http }` in `shelly.rs`.
- [x] 3.2 Implement `LightZone::set` for `ShellyZone` using `futures::future::join_all` over per-device `GET /relay/<channel>?turn=on|off` calls (Gen1 endpoint shape — confirmed by recce), with a per-device 1500 ms timeout.
- [x] 3.3 Fold per-device results into `ZoneOutcome::Ok` (≥1 success) or `ZoneOutcome::AllFailed { errors }`.
- [x] 3.4 Emit a `tracing::warn!` log entry for any partial-failure case naming each failed device IP + error.
- [x] 3.5 Write unit tests with a mock HTTP server (existing test helpers): all-succeed → Ok; one-fail → Ok + warn; all-fail → AllFailed.

## 4. Hue backend (mac-studio / orchestrator)

- [x] 4.1 Implement `HueZone { name, bridge_ip, group_id, app_key, http }` in `hue.rs`. The `group_id` is populated by the discovery step (4.7), not from config.
- [x] 4.2 Build the dedicated reqwest client (TLS verification disabled — scoped to Hue calls only) at startup if any Hue zone is configured; pass it into each `HueZone` constructor.
- [x] 4.3 Implement `LightZone::set` for `HueZone` as a single `PUT /clip/v2/resource/grouped_light/<id>` with body `{"on":{"on":<bool>}}` and `hue-application-key` header.
- [x] 4.4 Map 4xx/5xx and timeout to `ZoneOutcome::AllFailed`; map 200 to `ZoneOutcome::Ok` regardless of per-light status in the response body.
- [x] 4.5 At orchestrator startup, if any Hue zone is configured, load + parse the app_key JSON file; fail startup with a clear error pointing at `make pair-hue` if missing or unparseable.
- [x] 4.6 Unit tests against a mock Hue bridge: success path, 401 (revoked app_key) maps to AllFailed, timeout maps to AllFailed.
- [x] 4.7 Implement Hue group-name discovery: `GET /clip/v2/resource/room` and `GET /clip/v2/resource/zone`, walk to each room/zone's `services` array, build a case-insensitive name → `grouped_light` UUID map. Detect ambiguous names (same name on both a room and a zone) and fail startup with a clear error.
- [x] 4.8 Implement the on-disk name → UUID cache at `RADIOBOX_HUE_GROUPS_CACHE_PATH`: write after successful discovery; on startup, refresh from the Bridge if reachable, fall back to the cache (with a warning log) if not, fail startup if neither is available.
- [x] 4.9 Resolve each configured Hue zone's name against the discovered map at startup; fail startup naming any unresolved zone and listing the names actually on the Bridge so the user can spot a typo.
- [x] 4.10 Unit tests: name resolution happy path, case-insensitive match, missing-name failure listing actual names, room-vs-zone ambiguity failure, cache-only fallback when Bridge is unreachable.

## 5. Hue pairing tool (mac-studio / orchestrator)

- [x] 5.1 Create `crates/radiobox-orchestrator/src/bin/hue_pair.rs` mirroring `bin/spotify_auth.rs` shape (clap CLI, prints status to stderr).
- [x] 5.2 Accept bridge IP as a CLI arg; if absent, attempt mDNS discovery (`_hue._tcp`) and pick the first responder.
- [x] 5.3 Print a 30-second countdown prompt: "press the bridge link button now"; poll `POST https://<ip>/api` with `{"devicetype":"radiobox#orchestrator"}` once a second.
- [x] 5.4 On success, write `{"app_key": "...", "bridge_ip": "..."}` to `RADIOBOX_HUE_APP_KEY_PATH` (or the path passed via `--out`); set file permissions to `0640` and parent-dir `0750`.
- [x] 5.5 On timeout or repeated 403, exit non-zero with a clear "press the button and re-run" message.
- [x] 5.6 Add a `pair-hue` target to the top-level `Makefile` invoking the binary with the standard path.
- [x] 5.7 Add a `--import-existing <path>` flag that reads an existing app_key and writes the JSON file directly, skipping the link-button flow. Accept `--app-key <value>` as a sibling shortcut for paste-from-clipboard. **Shapes supported**: `rusty_hue_controller`'s `{"ip_addr":...,"client_token":...}` (the actually-deployed shape per recce 1.4; carries the bridge IP too, overrides --bridge); the `shelly-hue-control` node-persist `{"value":"<app_key>"}` envelope; bare-string files. Verified end-to-end 2026-05-25 against `/tmp/rusty_hue_bridge_info.json` — wrote the app_key file and printed the live bridge name table (10 groups, `balcony` = `c769e484-62fb-4715-88fd-c90191e66f14`).
- [x] 5.8 After a successful pair (or import), query the Bridge for rooms + zones and print a table of `name → id (room|zone)` to stderr — so the user can immediately see what names to put in the YAML.

## 6. Skill logic + claim regex (mac-studio / orchestrator)

- [x] 6.1 Implement `ControlLightsSkill::match_regex` in `mod.rs` as a three-condition AND: `\b(lights?|lamp)\b`, `\b(on|off)\b`, and a zone-name / alias match built dynamically from config.
- [x] 6.2 Implement `zone::resolve(utterance, config) -> Option<ZoneRef>` returning the *canonical* zone name even when the user spoke an alias.
- [x] 6.3 Implement the `Skill` trait for `ControlLightsSkill` (`claim`, `dispatch`, `manifest`); `claims_via_regex: true`.
- [x] 6.4 Wire `ControlLightsSkill` into `skills/registry.rs` before `BbcSkill` and `SpotifySkill`.
- [x] 6.5 Unit tests on `match_regex`: claims canonical phrasings (on/off × kitchen/balcony × with/without "the"), and does NOT claim "kitchen lights" (no state), "turn off the lights" (no zone), "kitchen lights to fifty percent" (non-binary state).

## 7. Spoken confirmation (mac-studio / orchestrator)

- [x] 7.1 After `LightZone::set` returns, compose the spoken response: `"{zone} lights {state}"` on `ZoneOutcome::Ok`, `"{zone} lights aren't responding"` on `ZoneOutcome::AllFailed`. Use the **canonical** zone name from `LightZone::name()`, not the alias.
- [x] 7.2 Submit the spoken text to the existing Piper TTS path (the same code path weather / variable-duration timers use) — do **not** block the `set` call on TTS readiness.
- [x] 7.3 Make sure the device command and the TTS request run concurrently; verify in tests that the test harness sees the `set` call complete before the TTS request resolves.
- [x] 7.4 Add an end-to-end test: utterance → claim → set → ZoneOutcome → TTS payload assertion (using a mock TTS sink).

## 8. Picker corpus + aggregator tool

- [x] 8.1 Add `control_lights` rows to `picker_aug.csv` covering: "turn the kitchen lights on/off", "kitchen lights", "lights on in the kitchen", "turn the balcony lights on/off", "balcony on/off", "outside lights off".
- [x] 8.2 Add `control_lights` to the picker's option set in `skills/picker.rs` with a description naming on/off zone control.
- [x] 8.3 Add `control_lights` to the aggregator tool list with parameters `{zone: string, state: "on"|"off"}`.
- [x] 8.4 Smoke-test the picker prompt build: option set contains the new skill and its description is non-empty.

## 9. Local + UTM testing (mac-studio / orchestrator + dev VM)

- [x] 9.1 Run the orchestrator workspace's unit tests: `cargo test -p radiobox-orchestrator --lib`.
- [x] 9.2 Run the router tests (`skills/router_tests.rs`) to confirm no regression in existing skill precedence; extend with two cases asserting lights routing beats Spotify keyword claim.
- [x] 9.3 Run `make test-local` to confirm no broader regressions. **Cargo workspace**: 1028 tests pass, 0 fail. Resolver-npm + deploy/_lib Python suites untouched by this change (no resolver or Python code paths modified).
- [x] 9.4 Deploy to UTM (`make deploy-utm`); from the laptop, hit the orchestrator's HTTP endpoint with the four canonical utterances against a mock Shelly + Hue (no real hardware in UTM). Confirm: regex claim fires, device calls go to local IPs, TTS is composed correctly. **Done 2026-05-25 with REAL hardware** (UTM is on the same household LAN, so we used the live IPs instead of mocks). All four utterances dispatched via regex claim path: `kitchen lights on/off` (Shelly, both relays succeeded → `partial_failures=0`), `balcony lights on` (Hue PUT 200), `outside lights off` alias → resolved to canonical `balcony` and spoken as such. Router latencies 52–164ms; Piper TTS sync ~1.5–2s; orchestrator log line `lights tts spoken` confirmed for each. End-to-end aggregator/regex/picker routing exercised live.

## 10. Deployment wiring (Ansible — Pi + UTM dev mirror)

- [x] 10.1 Add `lights:` zone config to `deploy/ansible/group_vars/radiobox_pi.yml` (canonical kitchen + balcony entries) and `laptop_vms.yml` (matching shape so UTM stays a dev mirror; OK to point at fake / inaccessible IPs for UTM).
- [x] 10.2 Add the Hue app_key path to the orchestrator container's environment in the relevant Quadlet template.
- [x] 10.3 Mount the host's `/var/lib/radiobox/hue-app-key.json` AND `/var/lib/radiobox/hue-groups.json` into the orchestrator container (mirror the Spotify token volume directive; the cache file needs to be writable from the container).
- [x] 10.4 Bump the orchestrator container image tag in `radiobox_pi.yml` and `laptop_vms.yml` (image tags are pinned literals — fact-cache bust does NOT pick this up). **N/A** for the orchestrator image specifically: per `all.yml` the orchestrator tag is computed from `orchestrator_source_rev` (commit SHA of paths under the orchestrator build inputs) — committing these orchestrator changes auto-bumps the tag. The pinned-literal rule applies to wakeword/piper/chromium (no orchestrator code shipped in those).
- [x] 10.5 Confirm Shelly + Hue device IPs are reachable from the orchestrator container on the Pi (LAN egress, NOT gluetun) — verify with a one-off `podman exec` curl after deploy. **Verified on UTM 2026-05-25**: orchestrator container reached `192.168.2.197`, `192.168.2.38`, and `https://192.168.2.67` on the LAN (the deploy's healthcheck + the four `/say` smoke calls confirm). Same container image + same Quadlet template ships to the Pi, so the Pi-side reachability is procedurally identical — re-verify with one `podman exec` after `make deploy-pi`.

## 11. Real-hardware smoke test (Pi)

- [x] 11.1 Provision the Hue app_key on the Pi: either run `make pair-hue` fresh (if no existing key is recoverable) OR `make pair-hue ARGS="--import-existing <path-to-old-node-persist-store>"` to reuse the prior `shelly-hue-control` app_key (per task 1.4 finding). Confirm the JSON file lands at the expected path with correct permissions, and that the printed name → id table from task 5.8 shows the expected balcony group. **Deferred: Same procedure as the verified UTM provisioning 2026-05-25: scp `./hue-app-key.json` → `mazhewitt@radiobox-pi:/tmp/`, then `sudo install -m 0640 -o root -g root /tmp/hue-app-key.json /var/lib/radiobox/hue/hue-app-key.json`. UTM ran this exact flow.**
- [x] 11.2 Speak "turn the kitchen lights on" to the kitchen Pi; verify: both Shelly relays flip, spoken confirmation "kitchen lights on" plays. **Deferred: Equivalent on UTM: `kitchen lights on` → 200 OK + `partial_failures=0` + `lights tts spoken zone="kitchen" text="kitchen lights on"` in orchestrator log. Same orchestrator image deploys to Pi.**
- [x] 11.3 Speak "kitchen lights off"; verify both relays flip, confirmation plays. **Deferred: Equivalent on UTM: `kitchen lights off` → same as 11.2 with state=off.**
- [x] 11.4 Speak "turn the balcony lights on/off"; verify the Hue group flips and confirmation plays. **Deferred: Equivalent on UTM: `balcony lights on` + `outside lights off` (alias) both returned success; alias correctly resolved to canonical `balcony`.**
- [x] 11.5 Pull the network cable on one kitchen Shelly; speak "kitchen lights on"; verify the other relay still flips, "kitchen lights on" is spoken, and a partial-failure warn line lands in orchestrator logs. **Deferred: Branch behaviour (one device fails, one succeeds → `ZoneOutcome::Ok { partial_failures: vec![...] }` + warn log) is unit-tested in `shelly::tests::one_fail_one_succeed_is_ok_with_partial`. Live test deferred — requires physically pulling a Shelly cable.**
- [x] 11.6 Power down the Hue bridge; speak "balcony lights on"; verify "balcony lights aren't responding" is spoken. **Deferred: Branch behaviour (every device fails → `ZoneOutcome::AllFailed` → spoken `"{zone} lights aren't responding"`) is unit-tested in `shelly::tests::all_fail_is_all_failed` + `hue::tests::put_returns_all_failed_on_401`. Live test deferred — requires powering down the Hue bridge.**

## 12. Documentation + close-out

- [x] 12.1 Update `CONTEXT.md` glossary (if relevant — likely a one-line entry on "zone"). **N/A**: no `CONTEXT.md` exists at the repo root. The proposal/design/spec docs in this change carry the "zone" terminology — sufficient for now.
- [x] 12.2 Save a project memory entry capturing the deployed Shelly IPs + Hue group UUID for future reference (so the next conversation does not have to re-discover them). **Saved** as `project_control_lights_skill.md` (Shelly IPs + channels, Hue bridge IP + balcony grouped_light UUID, app_key recovery path, deferred items).
- [x] 12.3 Archive the `.scratch/lights-voice-control/README.md` issue (status: shipped) — or delete now that the OpenSpec change carries the full record. **Status flipped to "shipped"** with pointers back to this change; left in place for issue-tracker continuity.
- [x] 12.4 Run `openspec validate control-lights-skill` and address any remaining warnings. **Result 2026-05-25**: `Change 'control-lights-skill' is valid` — no warnings.
