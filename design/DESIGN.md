# Project Radiobox

A voice-controlled BBC audio player, built from open-source components and commodity hardware, replacing an Amazon Echo.

## Goals

- Voice-activated playback of BBC live radio, podcasts, and on-demand content
- Runs entirely on local hardware (no cloud dependencies beyond BBC streams)
- Budget: 300 CHF for new hardware (excludes existing Mac Studio)
- Prioritise simplicity and stability over feature completeness

---

# 1. Target state

Radiobox is a single device — a Raspberry Pi — that handles the full loop end-to-end: wake word, mic capture, speech understanding dispatch, content resolution, stream playback, and spoken response. The Pi has two external dependencies on the LAN: an Ollama server that runs the text-only speech-understanding model (intent → tool call), and a Whisper ASR server that transcribes captured WAVs to text before the LLM sees them. Any host with Ollama and sufficient GPU/Metal works as the inference host; in practice the Mac Studio serves both roles.

```
┌────────────────────────────────┐
│ Inference host (Mac Studio)    │
│   Ollama → Gemma 4 E4B-it      │
│   (audio in → tool call out)   │
└──────────────┬─────────────────┘
               │ LAN (gRPC: WAV → ASR transcript; HTTP: transcript → tool call)
               ▼
┌──────────────────────────────────────────────────────┐
│ Radiobox (Raspberry Pi)                              │
│                                                      │
│   root netns (LAN)                bbc netns (UK-only) │
│   ┌────────────────────────┐      ┌────────────────┐ │
│   │ orchestrator + MCP     │◀────▶│ resolver       │ │
│   │ (Rust, axum)           │ unix │  T1 RSS        │ │
│   │ voice bridge           │ sock │  T2 BBC API    │ │
│   │ Piper TTS              │      │  T3 Playwright │ │
│   │ OpenWakeWord           │      │ Chromium runtime│ │
│   │ mic + speaker (ALSA)   │      │ mpv            │ │
│   │ control / MCP HTTP     │      │ Gluetun        │ │
│   │ sshd, mDNS             │      │  → NordVPN UK  │ │
│   │ eth0 (LAN)             │      │ (no LAN route) │ │
│   └────────────────────────┘      └────────────────┘ │
└──────────────────────────────────────────────────────┘
```

## Network isolation

The Pi runs two Linux network namespaces so that UK-routed traffic is structurally separated from LAN traffic.

- **root netns** — orchestrator, MCP server, voice bridge, Piper, OpenWakeWord, mic, speaker, sshd, mDNS, apt, control API. Holds the host's primary interface (`eth0`) and the LAN default route; reaches the inference host. **No VPN runs in root netns** — root has direct LAN egress to the household WAN for Ollama and management traffic.
- **bbc netns** — resolver service (Tier 1/2/3 clients + headless Chromium), mpv. The namespace is provided by a long-running **Gluetun** container that terminates a single WireGuard session to NordVPN UK; Gluetun's container netns is bound into `/var/run/netns/bbc` so other services can join it via systemd's `NetworkNamespacePath=/var/run/netns/bbc`. Gluetun enforces an in-container firewall kill-switch — if the Nord tunnel drops, all egress is blocked rather than falling through. From `bbc`'s perspective, the world is one interface (`tun0`/`wg0` inside Gluetun) that egresses via the UK.

Cross-netns IPC is a unix socket on the shared filesystem. The orchestrator asks the resolver for a URL, tells it to play, and reads back status. No IP traffic crosses the boundary.

**Candidate ranking stays in root netns.** When the orchestrator needs to rank search candidates (on-demand programme resolution), it calls `POST /resolve/candidates` in the resolver to retrieve the candidate list, then performs ranking entirely in root netns — deterministic scoring first, Ollama call if still ambiguous. The Ollama traffic never crosses into `bbc` netns and never egresses through the UK VPN. Once a candidate is selected, the orchestrator calls `POST /play/chosen` in the resolver to complete VPID resolution and playback.

**Why Gluetun in `bbc`, not on-device WireGuard or upstream-router VPN:**
- A single mature container handles NordVPN auth, server selection, key rotation, and the kill-switch — provider concerns become a few env vars instead of bespoke scripting.
- The setup is **network-independent**: the Pi works on any internet-connected network (home, mobile hotspot, friend's house), no household-router configuration required. Slice 10 deployment is a `podman pull` + Quadlet, not a router-side ceremony.
- Provider lock-in dissolves — switching from Nord to Mullvad/Proton/IVPN later is a Gluetun env-var change.
- A single Nord session on the device avoids the per-key deduplication problem that breaks any "extract the live session and clone it" approach.
- Upstream-router VPN-routing was investigated and rejected: UniFi UCG cannot bridge a WireGuard VPN Server's peer subnet to a WireGuard VPN Client interface in its policy engine, and any MAC-based workaround ties the architecture to one specific household network.

Split-tunnel `AllowedIPs` is rejected because BBC CDN IPs drift, making the allowlist brittle. SOCKS-over-full-tunnel is rejected for per-app proxy config overhead and the leak risk on VPN drop. Bare on-device WireGuard (without Gluetun) is rejected because we'd be reimplementing kill-switch and key management ourselves with no payoff.

## Data flow

1. **Wake** — OpenWakeWord (root netns) detects the wake word; mic capture begins.
2. **Understand** — orchestrator runs the **skills router** (see "Skills" below for the full trait and three-path shape):
   - ASR (`radiobox-asr-server` on the Mac Studio: whisper.cpp + Metal, base.en weights) transcribes the captured WAV to text; warm p50 ~280 ms.
   - **Claim phase** (no LLM). The router walks the registered skill list; each skill's `claim` is a cheap regex probe. The first skill that returns `Some(Claim)` wins; its `dispatch` runs. Most turns hit this path (~80% in real use).
   - **Picker phase** (in-process classifier; ~50 ms p95). On all-claim-miss, when `RADIOBOX_SKILL_PICKER=1`, the orchestrator's picker emits one id from the four LLM-using skills (`weather`, `bbc`, `timer`, `shopping-list`) plus the fallthrough id. Three mechanisms selected via `RADIOBOX_SKILL_PICKER_KIND` (default `hybrid` post-S3.7): `classifier` runs a TF-IDF + multinomial LR model from `picker_weights.json` (<1 ms inference); `llm` is the pre-S3.7 Gemma 4 E4B-it call (~600 ms); `hybrid` runs the classifier first and only invokes the LLM picker when classifier confidence is below `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD` (default 0.7). The picker prompt sees only `{id, description}` pairs — no tool schemas. See the [`skill-routing` capability spec](../openspec/specs/skill-routing/spec.md).
   - **Scoped dispatch** (one warm LLM call). The selected skill's `dispatch` issues its own scoped chat call with that skill's `system_prompt_fragment` and its `tool_subset` only — no cross-skill noise. Warm p50 ~1.5–4 s depending on tool surface (weather/shopping: 1 tool; timer: 6; bbc: 3 + few-shot anchors).
   - **Aggregator fallthrough** (one warm LLM call). When the picker is off, invalid-response, or explicitly picks the fallthrough id, `LlmFallthroughSkill` runs with the assembled union of every skill's `system_prompt_fragment` and `tool_subset`. ASR is mandatory on `/listen` (the audio-multimodal LLM path is gone) — an unreachable ASR server surfaces as a Piper error TTS + 5xx by default (`RADIOBOX_ASR_FALLBACK=error`). The opt-in `RADIOBOX_ASR_FALLBACK=gemma_text` (test-only) routes the aggregator with a placeholder transcript so picker-failure / regression tests still exercise the LLM path.
   - Aggregator-safety-net invariant: the aggregator MUST include every picker-advertised skill's tools so picker-failure and `gemma_text`-fallback paths still reach them. Codified in the `skill-routing` capability spec.
3. **Dispatch** — orchestrator sends a `play(content_ref)` command to the resolver over the unix socket. The content reference is a logical name (station ID, programme ID, podcast slug + episode), never a URL.
4. **Resolve + play** — resolver picks the simplest tier that works, handles any session/auth concerns in-process, and hands the resulting URL to its co-resident mpv. mpv fetches over the VPN, decodes, and outputs to ALSA on the local speaker.
5. **Respond (optional)** — Piper synthesises any spoken reply on the Pi; audio goes straight to the speaker.

The only LAN round trips in a typical command are WAV-up / transcript-down to the ASR server, then transcript-up / tool-call-down to Ollama. Everything else stays on-box. **Stream URLs never leave the `bbc` netns.**

## Resolver contract

The orchestrator speaks to the resolver in logical references only:

- `play(content_ref)` — resolve and start playback
- `pause()` / `stop()`
- `state()` — canonical playback state (`playing | paused | stopped | loading | error | idle`, plus position/duration/source where applicable)

URLs never cross the netns boundary. The resolver picks the tier, handles session cookies, signed-URL refresh, and any tier fallback — all in-process, alongside the browser that holds the BBC session and the mpv that plays the stream.

An optional `resolve(content_ref) → url` side door exists on the resolver for inspection and debugging. It is not the primary path and not exposed to MCP clients; it is a local socket endpoint for operators.

## Why the Pi holds everything

- **Auth, VPN, and player co-locate.** Resolution needs a UK IP (provided by the Gluetun container that owns the `bbc` netns), a BBC session (held by the resolver's browser in the same netns), and a fast path to mpv (also in the same netns). Co-locating all three makes each an in-process concern instead of a network contract. BBC stream URLs often carry short-lived, origin-bound tokens; keeping them inside the resolver avoids cross-boundary refresh and session-binding work.
- **Orchestrator stays thin.** It speaks in logical references (`play(content_ref)`), not URLs. No knowledge of BBC URL shapes, token TTLs, or tier selection leaks into the control plane.
- **Piper next to the speaker.** TTS output is an in-process ALSA write, not a LAN audio stream.
- **The inference dependency is a single contract.** "Expose Ollama at `http://host:11434`." Replaceable with a Jetson, a mini-PC with an NPU, or a hosted model.
- **One deploy recipe.** A single Ansible control plane under `deploy/ansible/` provisions the whole system.

## Dev parity — VM mirrors the Pi

Iteration targets a laptop-hosted VM that is meant to converge on the Pi shape as closely as practical:

- Target dev shape: Debian ARM64, matching the Pi image as closely as practical. The active daily-driver VM runs under VMware Fusion (NAT networking) with macOS audio passthrough; Lima is retained only for from-scratch bootstrap validation (`make test-from-scratch-deployment`).
- **Same Ansible control plane** runs on both. Hardware-specific steps (audio HAT overlays, GPIO) sit behind inventory- or capability-driven branches, not in a separate recipe.
- Same netns layout (`bbc` netns provided by the Gluetun container, no LAN reachability), same systemd unit files, same container images, same service topology.
- Same inference target — the VM points at the same Ollama host the Pi does. (Laptop-local Ollama is a supported variant for offline iteration.)

Delta is limited to things that only exist in hardware:
- No physical mic — use WAV fixtures or a USB mic passthrough.
- Emulated audio — expect ALSA quirks; real speaker output is validated on the Pi.

A change that works in the VM is expected to work on the Pi. The integration value comes from the netns, Gluetun, Chromium, mpv, and resolver stack being bit-for-bit the Pi configuration.

## Content tiers

The resolver tries tiers in order, preferring the simplest that works.

| Tier | Source | Needs | Handled by |
|------|--------|-------|------------|
| 1 | Podcast RSS (`podcasts.files.bbci.co.uk/{id}.rss`) | UK IP; hand-curated catalogue entry | Rust HTTP client in resolver inside `bbc` netns |
| 2 | BBC MediaSelector `pc/cvid` JSON API | UK IP only (geo-gated by BBC's X-Ip_is_uk_combined header) | Rust HTTP client in resolver; anonymous, no session cookies; signed URLs kept inside resolver |
| 3 | BBC Sounds web search + MediaSelector | UK IP + headless Chromium session in `bbc` netns | Playwright/Chromium in resolver, driven via accessibility tree (`ariaSnapshot`, `getByRole`). Searches `www.bbc.co.uk/sounds` for programme candidates. **RSS-promote-at-merge**: parallel HEAD probes against `podcasts.files.bbci.co.uk/{id}.rss` for brand candidates (5s timeout); 200 responses promoted to Tier 1. The orchestrator (root netns) applies deterministic title-overlap scoring and, when ambiguous, calls Ollama to rank remaining candidates. The chosen candidate's playable-item ID feeds back into Tier 2 for the final stream URL. Low-confidence queries return `unknown_entity` rather than playing the wrong show. |

Tier 3 is search and resolution only. The browser never plays audio; mpv does.

**Why the accessibility tree for Tier 3.** The BBC has legal obligations (Equality Act 2010, WCAG 2.1 AA) to maintain a robust accessibility layer. ARIA roles and accessible names are far more stable than CSS selectors, and Playwright has first-class support for it. Concretely: when a search returns multiple audio candidates (e.g. "PM", "Today"), the orchestrator parses the ARIA snapshot into a typed candidate list and calls the local Ollama-hosted Gemma model to rank them — the accessibility tree is compact enough to fit in a single ranking prompt alongside the spoken query.

**Why RSS-promote-at-merge.** Many BBC brand podcasts have public RSS feeds but do not appear in BBC's Sounds search results (or appear below less-relevant results). RSS feeds are lightweight and stable; for brands like Kitchen Cabinet that have both RSS and Sounds pages, RSS is preferred because it avoids browser automation. Brands without RSS (like daily news programmes "PM" and "Today") fall through to Tier 3 browser search and the anonymous `pc/cvid` MediaSelector shape.

## Voice pipeline

- **Wake word** — OpenWakeWord (Python) on the Pi; trainable, low CPU, sole long-running Python process on the device.
- **ASR (whisper-asr-server)** — `radiobox-asr-server` runs as a LaunchDaemon on the Mac Studio (`/Library/LaunchDaemons/co.radiobox.asr-server.plist`, deployed via `make deploy-macstudio`), exposing a tonic gRPC `Transcribe` RPC. Implementation: `whisper-rs` v0.16 (whisper.cpp FFI) with Metal + CoreML features, base.en weights (`ggml-base.en.bin`). Cold start ~60–120 s on first run while Metal kernels JIT-compile (then cached); warm p50 server-side ~159 ms on M1 Max. Every captured WAV goes here first; the resulting transcript drives the skills router.
- **Skills router** — see the "Skills" section. Replaces the previous monolithic Gemma-with-all-tools intent layer with a three-path shape: cheap regex claim → picker LLM (text-only, one-token id) → scoped LLM (one skill's prompt + tools) → aggregator fallthrough (audio-only / picker-failure safety net). ~80% of real usage stops at the claim phase at zero LLM cost.
- **Speech understanding (picker + scoped + aggregator)** — Gemma 4 E4B-it served by Ollama on the inference host. The picker call is text-only (sees `{id, description}` pairs, no tool schemas); the scoped call is text + optional audio with one skill's tool subset; the aggregator call sees the union of every skill's prompt fragment + tool subset. Native function calling. ~4 GB quantised. Entity resolution (name → canonical ID) happens on the Pi in Rust against `radiobox-common` mappings.
- **Activations buffer** — the orchestrator writes the last 100 wake-triggered utterances to disk (audio WAV + ASR transcript + chosen skill + dispatched action + outcome). Local-only, FIFO eviction, capped at ~5 MB. Feeds offline evaluation: regex-coverage analysis, prompt regression tests, audio-vs-text accuracy spikes.
- **TTS** — Piper on the Pi, in-process ALSA write to the local speaker.

## Skills

The orchestrator owns a registry of **skills**. A skill is the unit of intent handling; it bundles regex routes, optional LLM prompt + tools, and the action handlers that execute the resulting commands. Voice utterances and MCP tool calls are two front-ends to the same skill action surface — the same `dispatch` runs whether invoked by the router or by an external MCP client.

```rust
#[async_trait]
trait Skill {
    fn id(&self) -> &'static str;

    /// One-line description shown to the skill-picker LLM.
    fn description(&self) -> &'static str { self.id() }

    /// Cheap "is this mine?" probe — regex match or fast lookup.
    /// MUST NOT call an LLM or do network I/O.
    async fn claim(&self, ctx: &Ctx, utt: &Utterance) -> Option<Claim>;

    /// Commit to handling. May issue a scoped LLM call for paraphrases
    /// the cheap probe doesn't catch. Sees only this skill's tool list.
    async fn dispatch(&self, ctx: &Ctx, utt: &Utterance, claim: Claim)
        -> Result<SkillOutcome, SkillFailure>;

    /// Per-skill system-prompt fragment contributed to the aggregator
    /// (audio-only / picker-failure safety net).
    fn system_prompt_fragment(&self) -> Option<&'static str> { None }

    /// Per-skill tool schemas contributed to the aggregator.
    fn tool_subset(&self) -> Vec<Value> { Vec::new() }
}

struct Utterance { text: String, audio: Option<Vec<u8>> }
```

A skill may be:

- **Pure regex** (no LLM, no tools): `playback_control`, `stop_everything`, `now_playing` — closed grammars handled deterministically. Free at runtime, unit-testable, no token cost.
- **Regex-only** (shipped S5, 2026-05-25): `control_lights` — voice on/off control for Shelly relays and Hue bridges; deterministic claim regex on zone name + "lights" keyword, direct HTTP dispatch to local LAN endpoints, live Piper confirmation, no aggregator fallback needed.
- **Mixed: regex fast path + scoped LLM call** (post-S3.5/S3.6): `bbc`, `timer`, `shopping-list`, `weather`. The skill's `claim` matches a deterministic regex when one applies; `dispatch` either runs the cached fast path or issues a scoped LLM call with the skill's own prompt fragment + its own tool subset. The picker (when `RADIOBOX_SKILL_PICKER=1`) selects which scoped skill handles paraphrases the regex misses.

Three routing paths per turn (recorded as `route_path` in the activations buffer):

1. **`claimed`** — a skill's `claim` returns `Some`; that skill's `dispatch` runs. No LLM call. Most turns hit this.
2. **`picker_routed`** — every `claim` returns `None`, the skill-picker LLM picks an advertised skill id, and that skill's scoped `dispatch` runs. One picker call + one scoped call.
3. **`aggregator_fallthrough`** — the picker is off, returns invalid, or picks the fallthrough id (`llm_fallthrough`). The aggregator runs the assembled union prompt + union tool list. This is the audio-only and picker-failure safety net; the aggregator MUST include every picker-advertised skill's tools so this path always reaches them. See the `skill-routing` capability spec.

**Provider routing.** The orchestrator holds a `current_provider: Arc<RwLock<Provider { Bbc, Spotify }>>` on `AppState`. It starts at `Bbc`, flips to `Spotify` on a successful Spotify play, and flips back on a successful BBC play. `playback_control` (`pause` / `resume` / `stop`) and `now_playing` consult it and route to the right backend — Spotify Web API when the provider is `Spotify`, the existing resolver `/state` and `/control` paths when it's `Bbc`. Stop / pause / now-playing do NOT flip the provider; the provider is sticky on whichever backend most recently played. The current value is surfaced on every activations record under `routing.current_provider` so reviewers can see which backend a turn flowed through.

**Spotify skill shape (shipped 2026-05-15, S4; podcast surface added 2026-05-30).** Spotify ships as a regex-claim skill — claim regex `\b(spotify|album|track|artist|playlist|podcast)\b` (case-insensitive, word-bounded) wins as long as the utterance does not also contain `\bbbc\b` (BBC's keyword claim is registered ahead of Spotify and takes precedence). The skill's `dispatch` first runs a fast-path regex (`play X on spotify`) that extracts a clean query in <1ms, then falls through to a scoped LLM call on the warm Gemma chat surface with tool list `[play_spotify]` for anything the fast path misses. Search ranking is a pure heuristic, not an LLM rerank: top-artist exact-name match wins, otherwise prefer a Spotify-owned playlist (`owner.id == "spotify"`), then top album, then any playlist. `play_spotify` is ALSO included in the aggregator's tool union as an ASR-degraded safety net — see `feedback_add_play_spotify_to_aggregator`; the original "regex is reliable enough" reasoning didn't hold once the `gemma_text` fallback path landed. The `SpotifyClient` lives in the orchestrator crate (not the resolver), bind-mounting a long-lived refresh token from `/var/lib/radiobox/spotify/spotify-token.json`. Audio playback is dispatched via librespot (Spotify Connect receiver) running in its own Quadlet container on the same host as the orchestrator. The `podcast` marker noun (`the podcast <X>` / `<X> podcast` / `the <X> podcast`) sets a `show` field on `StructuredQuery`, routes through `type=show` search, and dispatches `{"context_uri": "spotify:show:<id>"}` so Spotify Connect handles episode selection server-side; the BBC `podcasts` capability is BBC-only and does NOT participate in this routing even when the named show is also in `resolver/podcasts.yaml`.

See `design/sequence-diagrams.md` for the end-to-end Spotify play sequence.

**Foreground modes** (recipe sessions, phone calls — interactions whose state changes how subsequent utterances are interpreted) are deferred. When introduced, modes will compose with the skill registry: an active mode overrides the skill list (its own skills first, plus a declared "bleed-through" subset of default skills like timers and playback control). No mode infrastructure exists today.

## MCP server

The orchestrator exposes the same tool surface Gemma sees, served from the Pi over the LAN. MCP clients (Claude desktop, other agents) connect to the Pi. All tools are logical — they do not return or accept stream URLs; they delegate to the resolver's `play(content_ref)` contract internally.

| Tool | Description |
|------|-------------|
| `play_live_radio` | Play a BBC live radio station by name or ID |
| `play_audio` | Play any on-demand audio (podcast or programme) by name; resolver picks Tier 1 RSS or Tier 3 search |
| `search_bbc_sounds` | Search the BBC Sounds catalogue |
| `playback_control` | Pause, resume, stop, adjust volume |
| `now_playing` | Return current playback status |
| `add_to_shopping_list` | Post one item to the per-host configured WhatsApp group via the bridged whatsmeow session |

The `add_to_shopping_list` tool wraps the `verygoodplugins/whatsapp-mcp` Go bridge's `POST /api/send`. The bridge's other 13 MCP tools (`send_message`, `list_chats`, etc.) are deliberately NOT surfaced — the orchestrator wraps a strict subset behind purpose-bound tools to keep the LLM's surface minimal and prevent unintended WhatsApp operations.

Each MCP tool is an alias for a skill action: the same `dispatch` handler runs whether invoked by voice (router → skill → dispatch) or by an external MCP client (HTTP → skill → dispatch). Adding a new MCP tool is the same operation as adding a new skill action.

## Packaging — containers

Each component ships as a container image. A fixed set of images deploys identically to the dev VM and the Pi.

- **Runtime: Podman + systemd (Quadlets).** Rootless where possible, but the VPN/netns owner remains rootful where its capabilities demand it. systemd `.container` units drive lifecycle. The canonical container-network pattern is now explicit: Gluetun owns the `bbc` netns, and every other `bbc`-resident container joins it with `--network=container:gluetun`.
- **Images**:
  - `gluetun` — VPN container that owns the `bbc` netns; terminates a single WireGuard or OpenVPN session to NordVPN UK; in-container kill-switch firewall. Started first; other `bbc`-attached containers depend on it.
  - `orchestrator` — Rust; root netns.
  - `resolver` — Rust + Node tier clients, session/auth handling, the browser-control surface that drives Tier 3, **and the bundled `mpv` player** (no separate `mpv` container); joins `bbc` via `--network=container:gluetun`. `/dev/snd` is passed through; mpv targets `--audio-device=alsa/<RADIOBOX_PLAYBACK_DEVICE>` so stream playback hits the operator-selected USB output (not the ALSA `default` PCM, which on the Pi is HDMI).
  - `chromium` — pinned Chromium runtime image plus the in-netns CDP relay; joins `bbc` via `--network=container:gluetun`.
  - `piper` — TTS; root netns; `/dev/snd` passthrough; `aplay -D <RADIOBOX_TTS_OUTPUT_DEVICE>` selects the playback device.
  - `wakeword` — Python + OpenWakeWord; root netns; mic device passthrough; `RADIOBOX_WAKE_CAPTURE_DEVICE` selects the capture device, `RADIOBOX_ACK_DEVICE` selects the canned-ack output device. The image ships pre-rendered ack/marker/confirm WAVs at `/opt/radiobox/canned/` (baked at build time from `sounds/canned/manifest.toml` via the same Piper image stage that ships at runtime).
  - `whatsapp` — Go bridge (`verygoodplugins/whatsapp-mcp`, pinned commit + Radiobox patches) wrapping `whatsmeow`; root netns, host networking, listener on `127.0.0.1:8092`. Patches add `POST /api/react` (▶️/❌ reactions on inbound commands) and an outbound webhook `WHATSAPP_INBOUND_WEBHOOK_URL` that POSTs each non-self text to the orchestrator's `/whatsapp/inbound` for command dispatch (see `add-whatsapp-control` change). The two patch files (`radiobox_react.go`, `radiobox_inbound.go`) live under `deploy/whatsapp/patches/`, with a unified diff (`0001-radiobox-hooks.patch`) applied at image-build time; the upstream bridge image stays usable without the patches if they're ever removed. Persists its WhatsApp Web session DB and message store in the named volume `radiobox-whatsapp-data` (mounted at `/app/store`); session survives container restarts and image upgrades, only `podman volume rm` forces a fresh QR-pair. Runs **outside** gluetun — WhatsApp is geo-neutral and routing it through the UK VPN would couple bridge availability to VPN session health. Pairing is opt-in via `make pair-whatsapp-{pi,utm}`; the bridge is not actively started during routine deploys (unpaired bridges cycle QRs, which probes WhatsApp's link-rate-limit on the dedicated Jarvis phone).
  - `librespot` — Spotify Connect receiver (`docker.io/giof71/librespot:bookworm-2026-03-14`, pinned tag — community-maintained image; librespot-org doesn't ship official builds). Root netns, `--network=host`, `/dev/snd` passthrough, `--ipc=host` so it shares the host's SysV-SHM namespace with the other audio containers (required for ALSA dmix to merge with piper / mpv on the same hardware sink — without `--ipc=host` each container instantiates its own dmix and contends for the hw slave). Outside gluetun — Spotify is not geo-gated for the kitchen account. First-boot pairing uses `--enable-oauth` over an SSH port-forward (port 8898) rather than mDNS, because WireGuard breaks mDNS hostname resolution for clients on the host LAN. Zeroconf advertisement uses `--zeroconf-backend libmdns` (no avahi-daemon dep). Audio target is the same baked ALSA alias as piper/mpv (`plug_C50` on Pi, `default` on the Fusion VM).
  - **Container-pinning policy.** Every image in the stack is pinned to a specific tag, never `latest`. Floating tags get bitten by upstream rebuilds (the librespot bring-up burned a half-day on a `0.6.0` tag that 403'd partway through bring-up). Inventory keeps the tag in `librespot_image_tag` (and equivalents) for explicit upgrade-via-PR semantics.
- **In-container ALSA configuration is baked, not host-mounted.** The `wakeword` and `piper` images ship a small `/etc/asound.conf` that defines a `default` PCM (plug → `hw:0,0` HDMI fallback) plus symbolic aliases for the current USB capture/output device. Without this, `aplay`/PortAudio in slim images fall back to a non-existent dmix slave (`pcm_dmix.c: unable to open slave`). The aliases also give PortAudio names it can match — it does **not** parse the standard `hw:CARD=name,DEV=n` symbolic syntax, so the wakeword's capture device must be one of the baked alias names (`plug_C50` for the Chat 50). `aplay`/`mpv` accept the standard ALSA syntax and use `plughw:CARD=…,DEV=…` for software rate/channel conversion.
- **`bbc` netns is the Gluetun container's netns.** It is still bind-mounted into `/var/run/netns/bbc` so it shows up as a named netns to the host for verifier probes and any transitional bare-metal services. The long-term container pattern is `--network=container:gluetun`, not direct `--network=ns:/var/run/netns/bbc` joins.
- **Cross-netns TCP is exceptional, not the target contract.** During the current VM transition, Gluetun's loopback port-publish is the canonical way to expose a `bbc`-internal TCP port back into root (today: CDP on `127.0.0.1:9222`). The end-state contract still prefers logical IPC and playback control over stream URLs or raw browser sockets crossing the boundary.
- **Same images on VM and Pi.** The deploy script installs Podman, starts the Gluetun container with NordVPN credentials, and `systemctl enable --now` the Quadlet units. Image tags are the unit of deploy; an upgrade is a pull plus a restart.
- **Hardware access** via explicit device passthrough (`--device /dev/snd`, mic, etc.) and volume mounts for persistent state (BBC storage state, Gluetun config). No privileged containers beyond what the VPN/netns owner requires.

## Language choices

| Component | Language | Rationale |
|-----------|----------|-----------|
| Orchestrator + MCP server | Rust (axum) | Long-running reliability, single binary |
| Tier 1 + 2 HTTP clients | Rust (reqwest) | Just HTTP |
| Tier 3 browser driver | Node (Playwright) | Canonical Playwright binding; best a11y-tree support |
| Resolver HTTP facade | Rust | Thin; wraps the above two |
| Wake word | Python (OpenWakeWord) | Open source, trainable; sole Python process on the Pi |
| Speech understanding | Gemma 4 E4B-it via Ollama | Multimodal, function-calling, ~4 GB |
| TTS | Piper | Fast, local, decent quality |

## Hardware

| Component | Purpose | Est. CHF |
|-----------|---------|----------|
| Raspberry Pi 5 (4 GB) + PSU + case + SD | Compute | 80–100 |
| Jabra Chat 50 (USB) — retired | Far-field mic + speaker in one USB enclosure (initial build) | 130–160 |
| ReSpeaker XVF3800 — current device | Far-field 4-mic array with on-chip hardware AEC + onboard DAC (drives the A10) | 70–90 |
| Dedicated Jarvis iPhone + PAYG SIM | Hosts the whatsmeow-paired WhatsApp account for `add_to_shopping_list`; one linked-device slot per host (Pi prod + Fusion dev = 2 of ~4 slots) | re-used (sunk cost) |
| Cabling, connectors, misc | — | 15–20 |
| **Total** (current Chat 50 build) | | **225–280** |

## Key technical decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| System topology | One Pi runs the full loop; Ollama is the only external dependency | Everything that shares UK-IP, session, and audio concerns lives on the same device; inference is a replaceable LAN dependency |
| Orchestrator location | Pi, root netns | Needs LAN (to reach Ollama) but not VPN; keeps the MCP surface on the device that owns the resources |
| Resolver location | Pi, `bbc` netns | Co-locates UK IP, session state, and player; makes cookie handling and proxy routing in-process concerns |
| Playback contract | Resolver owns playback; orchestrator issues `play(content_ref)` | BBC URLs carry short-lived origin-bound tokens; keeping them inside the resolver avoids cross-boundary refresh and session-binding problems. Orchestrator never holds URLs. |
| VPN | NordVPN, terminated by a Gluetun container running inside `bbc` netns | Single mature container handles auth, key rotation, server selection, kill-switch; provider-agnostic (env-var swap to switch); network-independent (no household-router config); single Nord session sidesteps per-key dedup |
| VPN routing | Linux netns + container netns sharing — `bbc` netns is bind-mounted from the Gluetun container; other containers join via `--network=container:gluetun` | One namespace serves both the netns probes and the container `--network` model; no per-app proxy config; same shape on dev VM and Pi; no on-host WireGuard plumbing to maintain |
| Orchestrator language | Rust (axum) | Long-running reliability, single binary, no dependency rot |
| Browser driver language | Node (Playwright) | Canonical binding, best a11y-tree support |
| Browser automation strategy | Accessibility tree (ARIA roles) | Legally mandated stability, semantic, compact for LLM |
| Speech understanding | Gemma 4 E4B-it via Ollama, only as skill fallthrough | Bulk of intents handled by deterministic per-skill regex; LLM reserved for open-vocabulary cases |
| Voice intent dispatch | Skills router (regex-first per skill, LLM fallthrough per skill) | Closed-vocab intents handled deterministically; LLM only invoked for open-vocab; per-skill prompts stay minimal; new domains (Spotify, weather) ship as additive skills |
| Activation observability | Local rolling buffer of last 100 wake-triggered utterances (audio + ASR + outcome) | Empirical evaluation of any pipeline change without curated test sets; regex-coverage analysis from real usage |
| Wake word | OpenWakeWord | Open source, trainable, low CPU |
| TTS | Piper | Fast, local, decent quality |
| Audio output | Local ALSA on Pi, per-container device selection | No cross-host audio streaming; mpv (in resolver), Piper, and the wakeword canned ack each take their own `RADIOBOX_*_DEVICE` env var so `default` PCM fallback never silently routes to HDMI |
| Packaging | Podman + systemd Quadlets | Joins named netns natively; same images on dev VM and Pi |
| Dev environment | Debian ARM VM configured as Pi | Same OS, same setup script, same container images — delta only where hardware differs |
| Shopping-list write | WhatsApp via the verygoodplugins/whatsapp-mcp Go bridge, authenticated against a dedicated Jarvis iPhone (PAYG SIM) | Reuses an existing family chat the household already maintains; whatsmeow is the actively maintained whatsapp-web library; per-host `RADIOBOX_SHOPPING_LIST_GROUP_JID` keeps Pi (prod, family group) and Fusion VM (dev, separate test group) cleanly split with no hostname conditionals |

---

# 2. Current state

**What exists on disk and runs today.**

## Physical layout

- Development happens on a MacBook laptop. The Mac Studio runs the inference host (Ollama, currently `gemma4:latest`).
- **The Pi 5 satellite is live.** A Raspberry Pi 5 with a Jabra Chat 50 USB mic+speaker runs the full seven-container Podman/Quadlet stack (`gluetun`, `bbc-chromium`, `resolver`+`mpv`, `orchestrator`, `piper`, `wakeword`, `whatsapp`). `make deploy-pi` ships images, `make verify-pi` runs the 50+probe verification suite (idempotent rerun, post-reboot recovery, fixture-mode wake → /listen → resolver-playing all pass).
- The VMware Fusion Debian arm64 VM (NAT networking) remains the daily-driver dev mirror (`make test-all`, `make deploy-vm`, `make verify-vm`). Lima is retained only for from-scratch bootstrap validation (`make test-from-scratch-deployment`); Lima instances run null audio only.
- The laptop CLI is a thin HTTP client (`RADIOBOX_ORCHESTRATOR_URL`); orchestration runs in the orchestrator container on the Pi (and on the VM). Provisioning detects `/dev/snd/controlC0` at runtime and sets `RADIOBOX_TTS_AUDIO_OUT=alsa`/`RADIOBOX_AUDIO_OUT=alsa` if present; `null` mode is the fallback for guests without ALSA hardware (including Lima).
- **Piper TTS, wakeword, and stream playback are live on the Pi.** The audio output path is selected by the `pipewire_enabled` host_var (see the PipeWire two-zone bullet under Gaps): when `true` (the Fusion VM today, Pi after the cutover) every producer is a PipeWire client — piper and the wakeword cues via `pw-play --media-role=Notification`, mpv via `--ao=pipewire` pinned to the active zone's sink. When `false` (the Pi today; the rollback path) Piper synthesises via `aplay -D <RADIOBOX_TTS_OUTPUT_DEVICE>`, OpenWakeWord captures from `RADIOBOX_WAKE_CAPTURE_DEVICE` (a baked PortAudio alias, `plug_XVF3800`) and plays a satellite-local canned ack (one of three pre-rendered Piper WAVs from `[acks]` in the manifest) via `RADIOBOX_ACK_DEVICE` the moment VAD endpoints with speech; mpv inside the resolver streams via `--audio-device=alsa/<RADIOBOX_PLAYBACK_DEVICE>`. Either way all kitchen sinks land on the ReSpeaker XVF3800 (card `Array`), whose onboard DAC drives the A10 speaker.
- Slices 3 and 4 are archived. Fastify, Chromium, Gluetun, orchestrator, piper, and wakeword are all Podman/Quadlet-managed; the Quadlet `.container` files in `deploy/ansible/roles/quadlet_install/templates/` are the canonical deploy unit (was `deploy/satellite/quadlets/` pre-Slice 5).

## Running services

**resolver (Node, on the VM)** — Fastify inside Gluetun’s `bbc` netns (via `--network=container:radiobox-gluetun`). Owns all three content tiers (T1 RSS, T2 MediaSelector, T3 Playwright/Chromium) and playback (mpv child process with `/dev/snd` passthrough). The orchestrator speaks only in logical content references; stream URLs never leave this container. Gluetun publishes `127.0.0.1:3000:3000` back into root netns so the orchestrator can call over loopback. On browser-session corruption or disconnect, resolver performs in-process CDP recovery via `scheduleBrowserRecovery()` — Fastify stays alive through Chromium restarts. Endpoints:

```
POST /play             { "kind": "live_radio|podcast|programme", "name": "..." }  → starts playback
POST /pause
POST /stop
GET  /state                                      → canonical playback state (see below)
POST /resolve          { "kind": ..., "name": ... }  → { stream_url, ... }  (debug side door only)
GET  /health                                     → { vpn: { connected, detected_country, ... }, browser: { running, ... } }
GET  /status                                     → { session, page, playback } (503 when browser unavailable)
```

Canonical playback state:
```json
{
  "state": "playing|paused|stopped|loading|error|idle",
  "mediaTime": 10,
  "duration": 120,
  "source": "https://..."
}
```

The Quadlet-managed `radiobox-resolver.container` is ordered after Chromium but only `Wants=` it, so a Gluetun-driven Chromium restart does not tear down the Fastify service.

**radiobox-orchestrator (Rust, on the VM)** — axum HTTP server running as `radiobox-orchestrator.service` (Quadlet), in root netns. Holds no URLs, tier logic, or playback state — it dispatches `play/pause/stop/state` calls to the resolver over loopback HTTP and calls Ollama on the LAN for voice understanding. The laptop CLI calls this HTTP surface over LAN (`RADIOBOX_ORCHESTRATOR_URL`).

**MCP HTTP surface (canonical)**
- `GET /health` → orchestrator + dependency health (`ollama`, `resolver`, `tts`, `whatsapp`), always HTTP 200. The `whatsapp` block reports `reachable, base_url, last_check, group_jid, control_group_jid, inbound_listener, inbound_last_seen_at?, reason?` (no `group_resolved` — the Go bridge has no `list_chats` over HTTP, so misconfigured JIDs surface on first send/inbound via spoken `whatsapp_send_failed` / logged `whatsapp_inbound_dropped` rather than at startup). `inbound_last_seen_at` is the RFC3339 timestamp of the most recent `POST /whatsapp/inbound` receipt (dispatched OR dropped) — handy for "is the bridge actually pushing?" diagnostics.
- `GET /mcp/tools` and `GET /mcp/tools/now_playing`.
- `POST /mcp/tools/play_live_radio`, `POST /mcp/tools/play_audio`, `POST /mcp/tools/search_bbc_sounds`, `POST /mcp/tools/playback_control`, `POST /mcp/tools/add_to_shopping_list`.
- `POST /listen`, `POST /say`, `POST /voice/warmup`.
- Tool/voice endpoints use a uniform envelope: `{ ok, tool, result, error }`.
- Typed error kinds and HTTP statuses include `whatsapp_unreachable` (503) and `whatsapp_send_failed` (502) alongside the existing `validation` (400), `unknown_entity` (404), `resolver_unreachable` (503), `ollama_unreachable` (503), `resolve_failed` (502), `playback_failed` (502), `internal` (500). Two log-only kinds are emitted via structured logging but never propagate to the HTTP error envelope: `whatsapp_react_failed` (the `POST /api/react` call against the bridge failed; dispatch is still recorded as successful because the kitchen TTS already played) and `whatsapp_inbound_dropped` (the bridge POSTed a webhook we deliberately did not dispatch — `chat_jid_mismatch`, `control_jid_unset`, or `dedup_hit`).

CLI commands still exposed by the same binary:
- `radiobox play radio4`
- `radiobox play podcast in-our-time`
- `radiobox listen sounds/play-radio-4.wav` (voice pipeline: WAV → Ollama/Gemma → `ParsedCommand` → resolve → `ResolvedCommand` → playback)

**radiobox-piper (Rust, on the VM)** — Axum HTTP wrapper around the Piper TTS binary, running as `radiobox-piper.service` (Quadlet), loopback-bound at `127.0.0.1:8091`. Accepts `POST /speak { "text": "..." }`, synthesises WAV with Piper, and plays via `aplay` (ALSA) or discards (null mode). `RADIOBOX_TTS_AUDIO_OUT=alsa|null` is set by provisioning based on ALSA device presence. `/dev/snd` is passed through to the container; the container user is in the `audio` group so non-root `aplay` access works. Endpoints:

```
GET  /health   → { ready, audio_out, model_path, voice }
POST /speak    → { success, duration_ms, audio_out, voice, chars }
```

**radiobox-voice (Rust)** — thin wrapper over Ollama's OpenAI-compat endpoint. The voice intent call is text-only: the orchestrator transcribes the WAV via the ASR server first and feeds only the resulting transcript to Gemma. Thinking mode is a known issue (see gaps below).

**radiobox-whatsapp (Go, on the Pi and the VM)** — the `verygoodplugins/whatsapp-mcp` bridge built from a pinned commit, running as `radiobox-whatsapp.service` (Quadlet), root netns, host networking, listener on `127.0.0.1:8092` (env `WHATSAPP_BRIDGE_PORT`). Does **not** join the gluetun netns. Persists session state in the named volume `radiobox-whatsapp-data` (mounted at `/app/store`) so a paired session survives container restarts and image upgrades. The bridge auto-starts on host boot via `WantedBy=multi-user.target` (so a paired session resumes after a Pi reboot) but is NOT actively started by routine `make deploy-{pi,utm}` — pairing is operator-initiated via `make pair-whatsapp-{pi,utm}`. Endpoints used by the orchestrator:

```
GET  /api/health   → { status: "ok"|"disconnected", connected: bool, timestamp }
                     200 = paired+connected, 503 = listener up but not authenticated
POST /api/send     { recipient: "<jid>@g.us", message: "<text>" }
                     → { success: bool, message: string }
```

Group enumeration (operator JID discovery) reads the bridge's SQLite (`messages.db` `chats` table) directly via `make list-whatsapp-groups-{pi,utm}` — the bridge has no `list_chats` HTTP endpoint, only the Python FastMCP layer (which we don't deploy) queries it.

## Content tiers — current status

- **Tier 1 (RSS)** — working. TypeScript client inside resolver fetches and parses `podcasts.files.bbci.co.uk/{id}.rss` inside the `bbc` netns. Direct enclosure URLs or `open.live.bbc.co.uk/mediaselector` redirector URLs. Curated brand-specific feeds (hand-maintained in `resolver/src/catalog.ts`); includes both live-radio brand feeds and podcast feeds.
- **Tier 2 (MediaSelector)** — working. TypeScript client inside resolver fetches from `https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:{vpid}/format/json/cors/1`. Works anonymously — no Bearer JWT or cookies; geo-gated by UK egress IP alone (`X-Ip_is_uk_combined` header verified by BBC). Signed URLs carry short-lived origin-bound tokens; kept inside resolver to avoid cross-boundary refresh. Returns a prioritised connection list (`media[].connection[]`) that the resolver scores for playable codec/protocol (HLS/MPD, akamai_nonbidi + https preferred). Live radio supplies the DASH MPD URL directly; on-demand cases use the page's playable item ID (distinct from the URL slug). The legacy `apple-ipad-hls/vpid` shape required auth, returned `selectionunavailable` for most episodes, and is no longer used.
- **Tier 3 (Browser search)** — working. resolver searches `www.bbc.co.uk/sounds` inside a Chromium session running in `bbc` netns, navigates to candidate play pages, and extracts the playable-item ID from the embedded `playable_item` JSON. Returns a list of candidates with programme ID, title, and href; the orchestrator (running in root netns) ranks them deterministically or via Ollama if ambiguous. **RSS-promote-at-merge:** after Tier 3 search returns, resolver probes each `/sounds/brand/<id>` candidate with a parallel `HEAD` request to `podcasts.files.bbci.co.uk/<id>.rss` (5s timeout). Any 200 response is promoted to Tier 1, so brands like Kitchen Cabinet that have public RSS feeds are served via Tier 1 instead of Tier 3. Non-200 (404, timeout, network error) remain Tier 3. This avoids browser automation for brands where simple RSS exists. The chosen candidate's playable-item ID feeds back into Tier 2 for the final stream URL. The browser is a search/resolution surface only; mpv (also inside the resolver) is the player.

## Content resolution sequences

### Tier 1: Curated podcast (e.g. "In Our Time")
```
orchestrator       resolver          Playwright       MediaSelector    BBC CDN
     │                │                  │                 │              │
     │──play(audio)──▶│                  │                 │              │
     │                │ catalog lookup   │                 │              │
     │                │ (programme_id)   │                 │              │
     │                │ resolve RSS feed │                 │              │
     │                ├────────────────▶│─┐                │              │
     │                │◀────────────────┤ fetch & parse    │              │
     │                │  enclosure URL  │◀┤ .rss           │              │
     │                │                  │                 │              │
     │                │ start mpv        │                 │              │
     │                │  ↓               │                 │              │
     │◀──playing──────┤ (direct-to-CDN)  │                 │              │
     │                │                  │                 │    stream ◀──┤
```

### Tier 3: Non-curated brand with RSS ("The Kitchen Cabinet")
```
orchestrator       resolver          Playwright       MediaSelector    BBC CDN
     │                │                  │                 │              │
     │──play(audio)──▶│                  │                 │              │
     │                │                  │                 │              │
     │                │ search /sounds   │                 │              │
     │                ├────────────────▶│ (navigate)       │              │
     │                │ (ARIA snapshot)  │  find candidate  │              │
     │                │◀────────────────┤  /sounds/brand/X │              │
     │                │ [candidates]    │◀─┘                │              │
     │                │                  │                 │              │
     │                │ RSS-promote probe│                 │              │
     │                │ (parallel HEAD)  │                 │              │
     │                ├──────────────────────────────────▶ (200 OK)       │
     │                │ promote to tier1 │                 │              │
     │                │ (has public RSS) │                 │              │
     │                │                  │                 │              │
     │                │ resolve RSS feed │                 │              │
     │                ├────────────────▶│ (fetch podcast)  │              │
     │                │ enclosure URL    │◀─┘               │              │
     │                │                  │                 │              │
     │                │ start mpv        │                 │              │
     │                │  ↓               │                 │              │
     │◀──playing──────┤                  │                 │              │
     │                │                  │                 │    stream ◀──┤
```

### Tier 3: Non-curated brand without RSS ("Today", "PM", "More or Less")
```
orchestrator       resolver          Playwright       MediaSelector    BBC CDN
     │                │                  │                 │              │
     │──play(audio)──▶│                  │                 │              │
     │                │                  │                 │              │
     │                │ search /sounds   │                 │              │
     │                ├────────────────▶│ (navigate)       │              │
     │                │ (ARIA snapshot)  │  find candidate  │              │
     │                │◀────────────────┤  /sounds/play/Y  │              │
     │                │ [candidates]    │◀─┘                │              │
     │                │                  │                 │              │
     │                │ RSS-promote probe│                 │              │
     │                │ (parallel HEAD)  │                 │              │
     │                ├──────────────────────────────────▶ (404 or timeout)
     │                │ NO promotion     │                 │              │
     │                │ (no public RSS)  │                 │              │
     │                │                  │                 │              │
     │                │ orchestrator rank candidates       │              │
     │                │ (deterministic or Ollama)         │              │
     │                │ chose "Today" (tier3)             │              │
     │                │                  │                 │              │
     │                │ extract playable_item_id          │              │
     │                ├────────────────▶│ (navigate page)  │              │
     │                │ page's playable  │                 │              │
     │                │ _item JSON       │◀─┘               │              │
     │                │                  │                 │              │
     │                │ MediaSelector    │                 │              │
     │                │ pc/cvid request  │                 │              │
     │                │                  │                 │──────────────┤
     │                │                  │                 │ signed URL   │
     │                │                  │                 │◀──────────────┤
     │                │                  │                 │              │
     │                │ start mpv        │                 │              │
     │                │  ↓               │                 │              │
     │◀──playing──────┤                  │                 │              │
     │                │                  │                 │    stream ◀──┤
```

---

## Repository structure

```
radiobox/
├── DESIGN.md                          # this file
├── CLAUDE.md                          # project conventions for Claude Code
├── Cargo.toml                         # Rust workspace root
│
├── crates/
│   ├── radiobox-common/               # shared types, config, station/programme mappings
│   ├── radiobox-orchestrator/         # axum HTTP + CLI, MCP surface, resolver client
│   └── radiobox-voice/                # Ollama/Gemma wrapper, voice eval/helpers
│
├── tts/                               # Piper TTS HTTP wrapper (deploys to VM via Podman)
│   ├── src/main.rs                    # axum /speak + /health, piper + aplay invocation
│   └── Containerfile                  # Piper binary + en_US-amy-low model baked in
│
├── resolver/                        # Node browser-control service (deploys to VM)
│   ├── src/
│   │   ├── index.ts                   # Fastify HTTP server
│   │   ├── browser.ts                 # Playwright lifecycle
│   │   ├── playback.ts                # Playback verbs + canonical state mapping
│   │   ├── auth.ts                    # BBC ID session storage
│   │   ├── health.ts                  # Status/health
│   │   ├── tiers/
│   │   │   ├── tier1Rss.ts            # RSS feed fetching and parsing
│   │   │   └── tier2MediaSelector.ts  # MediaSelector pc/cvid queries
│   │   ├── mergedSearch.ts            # Tier 3 search + RSS-promote-at-merge
│   │   └── resolver.ts                # BBC Sounds search + on-demand metadata resolution
│   ├── chromium/                      # Chromium runtime image + entrypoint
│   └── tests/
│
├── openspec/
│   ├── specs/                         # live specs (one per capability)
│   └── changes/                       # pending + archived changes
│
├── deploy/
│   ├── lib/                           # shared remote/deploy helpers
│   ├── satellite/                     # Gluetun + Chromium provisioning and verification
│   └── vm/                            # resolver deployment and guest bootstrap helpers
│
└── sounds/                            # voice/eval corpus + manifests
```

Specs are centralised in `openspec/specs/`, not colocated in service directories — most capabilities cross the orchestrator / resolver boundary.

## Gaps between current and target

- **Pi target deployed and operator-verified end-to-end** (live wake → /listen → piper TTS + radio stream both audible on the Chat 50, May 2026). Topology gap closed; the laptop CLI remains a supported control surface but is no longer required.
- **Cross-netns control is still TCP/HTTP over the Gluetun port-map.** Orchestrator calls resolver at `127.0.0.1:3000` via Gluetun's loopback port-publish. Target state is unix-socket IPC, but the current TCP shape is operationally fine and "URLs never leave the bbc netns" is already satisfied.
- **Wake-word live mic loop validated on the Pi** (Chat 50 USB capture via PortAudio + `plug_C50` alias). The Fusion VM still uses fixture mode (`deploy/satellite/tests/wakeword-fixture-e2e.sh`) because emulated audio doesn't exercise the same hw path.
- **Audio is a single containerized PipeWire engine with a two-zone model** (openspec change `pipewire-airplay-zones`). One `radiobox-pipewire` container (PipeWire + WirePlumber, debian-trixie, graph clock 48 kHz with 44.1 kHz allowed) owns the ReSpeaker XVF3800 exclusively as the `kitchen` sink (the XVF's onboard DAC drives the A10 over 3.5 mm; on-chip hardware AEC preserved, 48 kHz firmware — DFU recovery tooling `deploy/scripts/xvf_flash.sh` retained). A `living_room` **pipe-sink** (44.1 kHz S16LE FIFO) feeds the `radiobox-airplay` sidecar: a `pyatv` AirPlay-2 sender (the Onkyo TX-NR6100 is AirPlay-2-only — legacy RAOP refused 403) that wakes/restores the receiver over eISCP (`PWR01`, input save/restore, `PWR00`), streams the FIFO, and answers reachability/volume/session HTTP to the resolver. Producers (resolver mpv `--ao=pipewire`, piper + wakeword cues via `pw-play`, librespot pulse backend) are PipeWire clients over a shared socket volume.
  - **Zones:** the resolver persists the zone preference and pins content to the active zone's sink at mpv launch (`--audio-device=pipewire/<sink>`); a switch kill+respawns the player there (live `pw-metadata` retargets do not move a running mpv on WirePlumber 0.5.8). The AirPlay session follows **content**, not the preference: an idle switch persists the preference only; the play opens the session. Voice cues are pinned always-kitchen via a `media.role=Notification` WirePlumber rule. Duck/volume/EQ are zone-aware: kitchen ducks mpv and rides the XVF `PCM` mixer; living-room volume goes through the sidecar (safe cap `RADIOBOX_LIVING_ROOM_VOLUME_CAP`), no duck/EQ to the Onkyo. An unreachable Onkyo fails the switch spoken-ly and falls mid-stream content back to the kitchen (switch-time check + 5 s reachability monitor + play-time re-probe with a sidecar-boot grace window).
  - **Gating + rollout:** everything rides the `pipewire_enabled` host_var — `true` on the dev VM (validated end-to-end 2026-06-10/11, audible BBC audio on the Onkyo over AirPlay), still `false` on the Pi pending the cutover validation (group 9 of the change). `false` keeps the legacy direct-ALSA/dmix path (`plug_XVF3800` aliases) as rollback. The `radiobox-audio-tee` daemon, Apple USB-C dongle fan-out, `snd-aloop` loopback, and the `xvf_audio_profile` selector are **decommissioned** — the satellite runs one PipeWire topology on the XVF's 48 kHz firmware.
- **MCP server surface is implemented for the current six-tool contract.** Remaining work is around future auth/versioning hardening, not core endpoint coverage.
- **Ollama OpenAI-compat endpoint reasoning:** no confirmed equivalent of `"think": false` from `/api/chat`. Reasoning tokens add ~150 tokens of generation per call, blowing the latency budget.
- **Gemma 4 audio-encoder accuracy** on real mic input (room noise, accents, far-field) untested; only clean macOS `say` TTS has been smoke-tested.
- **Widevine DRM behaviour** in headless Chromium on ARM Linux unverified (relevant for some on-demand content; live radio is unaffected).

---

# Open Questions

### Q1 (spike) — Dev VM audio default and fallback
Resolved and superseded. Originally resolved with Lima QEMU (`radiobox-lima-validate-qemu`): `audio.device: coreaudio` passthrough exposed `snd_hda_intel`; provisioning detected `/dev/snd/controlC0` and set `RADIOBOX_TTS_AUDIO_OUT=alsa`, wired `/dev/snd` into containers, and added the guest user to the `audio` group. Lima was preferred over multipass because multipass hard-codes QEMU args with no audio device.

**Superseded (2026-05):** Real audio validation is now reserved for the Fusion VM. Lima is null-audio only (no host audio passthrough) and is used only for from-scratch bootstrap validation (`make test-from-scratch-deployment`). Provisioning still detects `/dev/snd/controlC0` at runtime to handle both the Fusion VM (with audio) and Lima (without audio) guests — the Fusion VM gets `alsa` mode, Lima and headless environments get `null` mode automatically.
