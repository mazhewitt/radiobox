# Project Radiobox

A voice-controlled BBC audio player, built from open-source components and commodity hardware, replacing an Amazon Echo.

## Goals

- Voice-activated playback of BBC live radio, podcasts, and on-demand content
- Runs entirely on local hardware (no cloud dependencies beyond BBC streams)
- Budget: 300 CHF for new hardware (excludes existing Mac Studio)
- Prioritise simplicity and stability over feature completeness

---

# 1. Target state

Radiobox is a single device — a Raspberry Pi — that handles the full loop end-to-end: wake word, mic capture, speech understanding dispatch, content resolution, stream playback, and spoken response. The Pi has one external dependency: an Ollama server on the LAN that runs the multimodal speech-understanding model. Any host with Ollama and sufficient GPU/Metal works as the inference host; in practice the Mac Studio serves this role.

```
┌────────────────────────────────┐
│ Inference host (Mac Studio)    │
│   Ollama → Gemma 4 E4B-it      │
│   (audio in → tool call out)   │
└──────────────┬─────────────────┘
               │ LAN (HTTP: audio WAV up, tool call down)
               ▼
┌──────────────────────────────────────────────────────┐
│ Radiobox (Raspberry Pi)                              │
│                                                      │
│   root netns (LAN)                bbc netns (VPN)    │
│   ┌────────────────────────┐      ┌───────────────┐  │
│   │ orchestrator + MCP     │◀────▶│ resolver      │  │
│   │ (Rust, axum)           │ unix │  T1 RSS       │  │
│   │ voice bridge           │ sock │  T2 BBC API   │  │
│   │ Piper TTS              │      │  T3 Playwright│  │
│   │ OpenWakeWord           │      │     Chromium  │  │
│   │ mic + speaker (ALSA)   │      │ mpv           │  │
│   │ control / MCP HTTP     │      │ wg0 → UK      │  │
│   │ sshd, mDNS             │      │               │  │
│   │ eth0 (LAN)             │      │ (no LAN route)│  │
│   └────────────────────────┘      └───────────────┘  │
└──────────────────────────────────────────────────────┘
```

## Network isolation

The Pi runs two Linux network namespaces so that UK-routed traffic is structurally separated from LAN traffic.

- **root netns** — orchestrator, MCP server, voice bridge, Piper, OpenWakeWord, mic, speaker, sshd, mDNS, apt, control API. Has the LAN default route and reaches the inference host.
- **bbc netns** — resolver service (Tier 1/2/3 clients + headless Chromium), mpv, WireGuard (`wg0`). Only route is `wg0` to the UK. Cannot see the LAN — BBC-touching code cannot leak around the VPN.

Cross-netns IPC is a unix socket on the shared filesystem. The orchestrator asks the resolver for a URL, tells it to play, and reads back status. No IP traffic crosses the boundary.

Services run inside the `bbc` netns via systemd's `NetworkNamespacePath=/var/run/netns/bbc`.

Split-tunnel `AllowedIPs` is rejected because BBC CDN IPs drift, making the allowlist brittle. SOCKS-over-full-tunnel is rejected for per-app proxy config overhead and the leak risk on VPN drop.

## Data flow

1. **Wake** — OpenWakeWord (root netns) detects the wake word; mic capture begins.
2. **Understand** — orchestrator posts the audio clip to the inference host over LAN; Gemma 4 E4B-it returns a tool call (one forward pass, collapsing STT and intent). `radiobox-common` fuzzy-matches station/programme names to canonical IDs.
3. **Dispatch** — orchestrator sends a `play(content_ref)` command to the resolver over the unix socket. The content reference is a logical name (station ID, programme ID, podcast slug + episode), never a URL.
4. **Resolve + play** — resolver picks the simplest tier that works, handles any session/auth concerns in-process, and hands the resulting URL to its co-resident mpv. mpv fetches over the VPN, decodes, and outputs to ALSA on the local speaker.
5. **Respond (optional)** — Piper synthesises any spoken reply on the Pi; audio goes straight to the speaker.

The only LAN round trip in a typical command is audio-up / tool-call-down between the Pi and the inference host. Everything else stays on-box. **Stream URLs never leave the `bbc` netns.**

## Resolver contract

The orchestrator speaks to the resolver in logical references only:

- `play(content_ref)` — resolve and start playback
- `pause()` / `stop()`
- `state()` — canonical playback state (`playing | paused | stopped | loading | error | idle`, plus position/duration/source where applicable)

URLs never cross the netns boundary. The resolver picks the tier, handles session cookies, signed-URL refresh, and any tier fallback — all in-process, alongside the browser that holds the BBC session and the mpv that plays the stream.

An optional `resolve(content_ref) → url` side door exists on the resolver for inspection and debugging. It is not the primary path and not exposed to MCP clients; it is a local socket endpoint for operators.

## Why the Pi holds everything

- **Auth, VPN, and player co-locate.** Resolution needs a UK IP, a BBC session, and a fast path to mpv. Co-locating all three makes each an in-process concern instead of a network contract. BBC stream URLs often carry short-lived, origin-bound tokens; keeping them inside the resolver avoids cross-boundary refresh and session-binding work.
- **Orchestrator stays thin.** It speaks in logical references (`play(content_ref)`), not URLs. No knowledge of BBC URL shapes, token TTLs, or tier selection leaks into the control plane.
- **Piper next to the speaker.** TTS output is an in-process ALSA write, not a LAN audio stream.
- **The inference dependency is a single contract.** "Expose Ollama at `http://host:11434`." Replaceable with a Jetson, a mini-PC with an NPU, or a hosted model.
- **One deploy recipe.** A single `deploy/setup.sh` provisions the whole system.

## Dev parity — VM mirrors the Pi

Iteration happens against a Debian ARM VM on a laptop, configured as identically as practical to the Pi:

- Same OS and architecture (Debian ARM64, matches Raspberry Pi OS).
- **Same `deploy/setup.sh`** runs on both. Hardware-specific steps (audio HAT overlays, GPIO) sit behind capability checks inside the script, not in a separate recipe.
- Same netns layout (`bbc` netns with `wg0` as the only route), same systemd unit files, same container images, same service topology.
- Same inference target — the VM points at the same Ollama host the Pi does. (Laptop-local Ollama is a supported variant for offline iteration.)

Delta is limited to things that only exist in hardware:
- No physical mic — use WAV fixtures or a USB mic passthrough.
- Emulated audio — expect ALSA quirks; real speaker output is validated on the Pi.

A change that works in the VM is expected to work on the Pi. The integration value comes from the netns, VPN, Chromium, mpv, and resolver stack being bit-for-bit the Pi configuration.

## Content tiers

The resolver tries tiers in order, preferring the simplest that works.

| Tier | Source | Needs | Handled by |
|------|--------|-------|------------|
| 1 | Podcast RSS (`podcasts.files.bbci.co.uk/{id}.rss`) | None | Rust HTTP client in resolver |
| 2 | BBC RMS / MediaSelector JSON APIs | UK IP; sometimes BBC ID session cookies | Rust HTTP client in resolver; cookies read from local browser storage state |
| 3 | BBC Sounds web | UK IP + authenticated browser | Playwright/Chromium in resolver, driven via accessibility tree (`ariaSnapshot`, `getByRole`). Extracts a VPID, which feeds back into Tier 2 for the final stream URL. |

Tier 3 is URL-resolution only. The browser never plays audio; mpv does.

**Why the accessibility tree for Tier 3.** The BBC has legal obligations (Equality Act 2010, WCAG 2.1 AA) to maintain a robust accessibility layer. ARIA roles and accessible names are far more stable than CSS selectors, the tree is compact enough to pass to a local LLM for novel cases, and Playwright has first-class support for it.

## Voice pipeline

- **Wake word** — OpenWakeWord (Python) on the Pi; trainable, low CPU, sole long-running Python process on the device.
- **Speech understanding** — Gemma 4 E4B-it served by Ollama on the inference host. Multimodal: audio in, tool call out in one forward pass. Native function calling. ~4 GB quantised. Every tool carries a `heard_text` argument so the ASR transcript is always recoverable for debugging. Entity resolution (name → canonical ID) happens on the Pi in Rust against `radiobox-common` mappings.
- **Tool schema is the single source of truth** — the same function definitions bound to Gemma are exposed by the MCP server.
- **TTS** — Piper on the Pi, in-process ALSA write to the local speaker.

If Gemma's audio encoder proves inadequate on real mic input, the fallback is to split into `whisper-rs` STT + text-only Gemma intent. `radiobox-voice`'s public boundary (`audio → Command`) is unchanged, so the swap is internal.

## MCP server

The orchestrator exposes the same tool surface Gemma sees, served from the Pi over the LAN. MCP clients (Claude desktop, other agents) connect to the Pi. All tools are logical — they do not return or accept stream URLs; they delegate to the resolver's `play(content_ref)` contract internally.

| Tool | Description |
|------|-------------|
| `play_live_radio` | Play a BBC live radio station by name or ID |
| `play_podcast` | Play the latest (or a specific) episode of a BBC podcast |
| `play_programme` | Play an on-demand programme by name or ID |
| `search_bbc_sounds` | Search the BBC Sounds catalogue |
| `playback_control` | Pause, resume, stop, adjust volume |
| `now_playing` | Return current playback status |

## Packaging — containers

Each component ships as a container image. A fixed set of images deploys identically to the dev VM and the Pi.

- **Runtime: Podman + systemd (Quadlets).** Rootless where possible; systemd `.container` units drive lifecycle. Podman joins the named netns directly with `--network=ns:/var/run/netns/bbc`, so containers participate in the `bbc` netns without any bridge of their own.
- **Images**:
  - `orchestrator` — Rust; root netns
  - `resolver` — Node + Rust tier clients + headless Chromium; `bbc` netns
  - `mpv` — player; `bbc` netns; `/dev/snd` passthrough
  - `piper` — TTS; root netns; `/dev/snd` passthrough
  - `wakeword` — Python + OpenWakeWord; root netns; mic device passthrough
  - `wireguard` — `bbc` netns; owns `wg0`
- **Same images on VM and Pi.** The deploy script installs Podman, provisions netns + WireGuard config, and `systemctl enable --now` the Quadlet units. Image tags are the unit of deploy; an upgrade is a pull plus a restart.
- **Hardware access** via explicit device passthrough (`--device /dev/snd`, mic, etc.) and volume mounts for persistent state (BBC storage state, WireGuard config). No privileged containers.

## Language choices

| Component | Language | Rationale |
|-----------|----------|-----------|
| Orchestrator + MCP server | Rust (axum) | Long-running reliability, single binary |
| Tier 1 + 2 HTTP clients | Rust (reqwest) | Just HTTP |
| Tier 3 browser driver | Node (Playwright) | Canonical Playwright binding; best a11y-tree support |
| Resolver HTTP facade | Rust or Node | Thin; wraps the above two |
| Wake word | Python (OpenWakeWord) | Open source, trainable; sole Python process on the Pi |
| Speech understanding | Gemma 4 E4B-it via Ollama | Multimodal, function-calling, ~4 GB |
| TTS | Piper | Fast, local, decent quality |

## Hardware

| Component | Purpose | Est. CHF |
|-----------|---------|----------|
| Raspberry Pi 5 (4 GB) + PSU + case + SD | Compute | 80–100 |
| ReSpeaker USB 4-Mic Array | Far-field voice pickup | 45–55 |
| Small powered speaker (I2S DAC or USB) | Audio output | 20–30 |
| Cabling, connectors, misc | — | 15–20 |
| **Total** | | **160–205** |

## Key technical decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| System topology | One Pi runs the full loop; Ollama is the only external dependency | Everything that shares UK-IP, session, and audio concerns lives on the same device; inference is a replaceable LAN dependency |
| Orchestrator location | Pi, root netns | Needs LAN (to reach Ollama) but not VPN; keeps the MCP surface on the device that owns the resources |
| Resolver location | Pi, `bbc` netns | Co-locates UK IP, session state, and player; makes cookie handling and proxy routing in-process concerns |
| Playback contract | Resolver owns playback; orchestrator issues `play(content_ref)` | BBC URLs carry short-lived origin-bound tokens; keeping them inside the resolver avoids cross-boundary refresh and session-binding problems. Orchestrator never holds URLs. |
| VPN | WireGuard | Fast, simple, kernel-level on Linux |
| VPN routing | Linux network namespace isolation | Hard leak-proof guarantee; no per-app proxy config |
| Orchestrator language | Rust (axum) | Long-running reliability, single binary, no dependency rot |
| Browser driver language | Node (Playwright) | Canonical binding, best a11y-tree support |
| Browser automation strategy | Accessibility tree (ARIA roles) | Legally mandated stability, semantic, compact for LLM |
| Speech understanding | Gemma 4 E4B-it via Ollama | Collapses STT + intent into one forward pass |
| Wake word | OpenWakeWord | Open source, trainable, low CPU |
| TTS | Piper | Fast, local, decent quality |
| Audio output | Local ALSA on Pi | No cross-host audio streaming; mpv and Piper decode next to the speaker |
| Packaging | Podman + systemd Quadlets | Joins named netns natively; same images on dev VM and Pi |
| Dev environment | Debian ARM VM configured as Pi | Same OS, same setup script, same container images — delta only where hardware differs |

---

# 2. Current state

**What exists on disk and runs today.**

## Physical layout

- Development happens on a MacBook laptop. The Mac Studio is the deployment target for the brain but day-to-day dev runs on the laptop.
- A Linux VM (UTM, Debian ARM) on the Mac Studio hosts WireGuard + headless Chromium + the Node vm-service. This VM currently stands in for the Pi satellite.
- **No Pi hardware yet.** No network namespaces anywhere — the VM is a single namespace whose default route is WireGuard.
- Audio plays out of laptop speakers via the `LocalMpv` playback target, or out of the VM via the legacy `VmMpv` target.

## Running services

**vm-service (Node, on the VM)** — Fastify + Playwright-driven Chromium. Endpoints:

```
POST /navigate         { "url": ... }
POST /snapshot         { "selector": ... }      → YAML a11y tree
POST /action           { "role": ..., "name": ... }
POST /search           { "query": ... }         → navigates + returns results as a11y tree
POST /playback/play                              → starts playback, waits for state → playing|loading
POST /playback/pause
POST /playback/stop
GET  /playback/state                             → canonical state shape (see below)
GET  /health                                     → { vpn: { connected, detected_country, ... }, browser: { running, ... } }
GET  /status                                     → { session, page, playback } (503 when browser unavailable)
POST /evaluate         { "script": ... }         → escape hatch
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

Browser disconnect exits the process; systemd restarts it.

**radiobox-orchestrator (Rust, on Mac Studio / laptop)** — axum HTTP server with tier routing, VPN-gated routing (checks vm-service `/health` before Tier 2/3 delegation), and a CLI. Commands:
- `radiobox play radio4`
- `radiobox play podcast in-our-time`
- `radiobox listen sounds/play-radio-4.wav` (voice pipeline: WAV → Ollama/Gemma → `ResolvedCommand` → resolve → playback)

**Playback target seam** — `RADIOBOX_PLAYBACK_TARGET` selects:
- `LocalMpv` — `mpv --no-video <url>` on the host running the orchestrator (the laptop today, the Pi eventually). Auto-routes through `SOCKS_PROXY` if a HEAD on the URL returns non-2xx/3xx.
- `VmMpv` — legacy `ssh $VM_SSH mpv …` into the VM.
- `DryRun` — HEAD-checks the URL but never spawns mpv. Exercised by the level-4 CI regression test.

**radiobox-voice (Rust)** — thin wrapper over Ollama's OpenAI-compat endpoint. Audio is sent as an `input_audio` content part with base64-encoded WAV. Thinking mode is a known issue (see gaps below).

## Content tiers — current status

- **Tier 1 (RSS)** — working. Rust fetches and parses.
- **Tier 2 (MediaSelector)** — **broken upstream for live radio.** `open.live.bbc.co.uk/mediaselector/.../vpid/bbc_radio_fourfm` returns `selectionunavailable` regardless of IP or auth. The BBC web player actually uses a DASH manifest URL derived from the station ID (`https://as-dash-uk.live.cf.md.bbci.co.uk/.../bbc_radio_fourfm-audio=320000-{seg}.m4s`); HEAD against that returns 200 over SOCKS+UK-VPN. Not wired into the orchestrator yet.
- **Tier 3 (browser)** — used for both URL extraction and (legacy) in-browser audio playback. In-browser audio does not work in the VM Chromium (codec bug). URL extraction for on-demand programmes works.
- **Exclusives / session auth** — an open change (`tier3-exclusives-via-session`) sketched a cookie-handoff from vm-service to the orchestrator. Reflection against the target state showed this handoff is an artifact of resolution living on the wrong side of the VPN; that change is up for re-scoping.

## Repository structure

```
radiobox/
├── DESIGN.md                          # this file
├── CLAUDE.md                          # project conventions for Claude Code
├── Cargo.toml                         # Rust workspace root
│
├── crates/
│   ├── radiobox-orchestrator/         # axum HTTP + MCP server, tier routing
│   ├── radiobox-tiers/                # RSS, BBC API, VM bridge clients
│   ├── radiobox-voice/                # Ollama/Gemma wrapper, TTS
│   ├── radiobox-audio/                # audio routing
│   └── radiobox-common/               # shared types, config, station/programme mappings
│
├── vm-service/                        # Node browser-control service (deploys to VM)
│   ├── src/
│   │   ├── index.ts                   # Fastify HTTP server
│   │   ├── browser.ts                 # Playwright lifecycle
│   │   ├── playback.ts                # Playback verbs + canonical state mapping
│   │   ├── auth.ts                    # BBC ID session storage
│   │   └── health.ts                  # Status/health
│   └── tests/
│
├── satellite/                         # Pi: wake word + audio I/O (Python)
│   └── src/
│       ├── wakeword.py                # OpenWakeWord listener
│       └── audio_bridge.py            # Mic stream to brain, speaker sink
│
├── openspec/
│   ├── specs/                         # live specs (one per capability)
│   └── changes/                       # pending + archived changes
│
├── deploy/
│   ├── vm/                            # VM provisioning (current dev target)
│   └── satellite/                     # Pi provisioning (stub)
│
└── tests/integration/                 # cross-boundary integration tests
```

Specs are centralised in `openspec/specs/`, not colocated in service directories — most capabilities cross the orchestrator / vm-service boundary.

## Gaps between current and target

- **No Pi.** No network namespaces. The Pi's future role is split today across the Mac Studio VM (browser, VPN, legacy mpv) and the laptop (orchestrator, LocalMpv).
- **Orchestrator is on the wrong host.** Target places it on the Pi alongside the resolver and player; today it runs on the laptop and talks to the VM over the LAN.
- **No containerisation.** Services run directly from `cargo run` / `npm start` / `ssh … mpv …`. Target packages each component as a Podman container with systemd Quadlet units.
- **Dev VM is not Pi-shaped.** Today the VM runs the Node `vm-service` only, with a single netns and WireGuard as the default route. Target is a Debian ARM VM configured identically to the Pi: netns split, same setup script, same containers, same topology.
- **Resolution split across hosts.** VM browser extracts VPIDs; laptop orchestrator calls MediaSelector directly. Target colocates both inside a single resolver in the `bbc` netns.
- **Tier 2 MediaSelector returns `selectionunavailable`** for live radio; needs replacing with the DASH-manifest URL pattern the web player uses.
- **VM Chromium can't decode BBC HLS** — only relevant because the legacy in-browser-playback path still exists.
- **No wake-word loop.** `radiobox listen …` takes a WAV file, not a live mic.
- **MCP server surface is partially implemented.**
- **Ollama OpenAI-compat endpoint reasoning:** no confirmed equivalent of `"think": false` from `/api/chat`. Reasoning tokens add ~150 tokens of generation per call, blowing the latency budget.
- **Gemma 4 audio-encoder accuracy** on real mic input (room noise, accents, far-field) untested; only clean macOS `say` TTS has been smoke-tested.
- **Widevine DRM behaviour** in headless Chromium on ARM Linux unverified (relevant for some on-demand content; live radio is unaffected).
