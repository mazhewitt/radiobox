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

**Why Gluetun in `bbc`, not on-device WireGuard or upstream-router VPN:**
- A single mature container handles NordVPN auth, server selection, key rotation, and the kill-switch — provider concerns become a few env vars instead of bespoke scripting.
- The setup is **network-independent**: the Pi works on any internet-connected network (home, mobile hotspot, friend's house), no household-router configuration required. Slice 10 deployment is a `podman pull` + Quadlet, not a router-side ceremony.
- Provider lock-in dissolves — switching from Nord to Mullvad/Proton/IVPN later is a Gluetun env-var change.
- A single Nord session on the device avoids the per-key deduplication problem that breaks any "extract the live session and clone it" approach.
- Upstream-router VPN-routing was investigated and rejected: UniFi UCG cannot bridge a WireGuard VPN Server's peer subnet to a WireGuard VPN Client interface in its policy engine, and any MAC-based workaround ties the architecture to one specific household network.

Split-tunnel `AllowedIPs` is rejected because BBC CDN IPs drift, making the allowlist brittle. SOCKS-over-full-tunnel is rejected for per-app proxy config overhead and the leak risk on VPN drop. Bare on-device WireGuard (without Gluetun) is rejected because we'd be reimplementing kill-switch and key management ourselves with no payoff.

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

- **Auth, VPN, and player co-locate.** Resolution needs a UK IP (provided by the Gluetun container that owns the `bbc` netns), a BBC session (held by the resolver's browser in the same netns), and a fast path to mpv (also in the same netns). Co-locating all three makes each an in-process concern instead of a network contract. BBC stream URLs often carry short-lived, origin-bound tokens; keeping them inside the resolver avoids cross-boundary refresh and session-binding work.
- **Orchestrator stays thin.** It speaks in logical references (`play(content_ref)`), not URLs. No knowledge of BBC URL shapes, token TTLs, or tier selection leaks into the control plane.
- **Piper next to the speaker.** TTS output is an in-process ALSA write, not a LAN audio stream.
- **The inference dependency is a single contract.** "Expose Ollama at `http://host:11434`." Replaceable with a Jetson, a mini-PC with an NPU, or a hosted model.
- **One deploy recipe.** A single `deploy/setup.sh` provisions the whole system.

## Dev parity — VM mirrors the Pi

Iteration targets a laptop-hosted VM that is meant to converge on the Pi shape as closely as practical:

- Target dev shape: Debian ARM64, matching the Pi image as closely as practical. The active daily-driver VM is now the Lima qemu guest with guest-local ALSA available.
- **Same `deploy/setup.sh`** runs on both. Hardware-specific steps (audio HAT overlays, GPIO) sit behind capability checks inside the script, not in a separate recipe.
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

- **Runtime: Podman + systemd (Quadlets).** Rootless where possible, but the VPN/netns owner remains rootful where its capabilities demand it. systemd `.container` units drive lifecycle. The canonical container-network pattern is now explicit: Gluetun owns the `bbc` netns, and every other `bbc`-resident container joins it with `--network=container:gluetun`.
- **Images**:
  - `gluetun` — VPN container that owns the `bbc` netns; terminates a single WireGuard session to NordVPN UK; in-container kill-switch firewall. Started first; other `bbc`-attached containers depend on it.
  - `orchestrator` — Rust; root netns.
  - `resolver` — Rust + Node tier clients, session/auth handling, and the browser-control surface that drives Tier 3; joins `bbc` via `--network=container:gluetun`.
  - `chromium` — pinned Chromium runtime image plus the in-netns CDP relay; joins `bbc` via `--network=container:gluetun`.
  - `mpv` — player; joins `bbc` via `--network=container:gluetun`; `/dev/snd` passthrough.
  - `piper` — TTS; root netns; `/dev/snd` passthrough.
  - `wakeword` — Python + OpenWakeWord; root netns; mic device passthrough.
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
| VPN | NordVPN, terminated by a Gluetun container running inside `bbc` netns | Single mature container handles auth, key rotation, server selection, kill-switch; provider-agnostic (env-var swap to switch); network-independent (no household-router config); single Nord session sidesteps per-key dedup |
| VPN routing | Linux netns + container netns sharing — `bbc` netns is bind-mounted from the Gluetun container; other containers join via `--network=container:gluetun` | One namespace serves both the netns probes and the container `--network` model; no per-app proxy config; same shape on dev VM and Pi; no on-host WireGuard plumbing to maintain |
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

- Development happens on a MacBook laptop. The Mac Studio remains the planned inference/deployment host for the brain, but the active daily-driver runtime now centres on the VM-hosted orchestrator.
- A laptop-hosted Lima Debian arm64 VM is the active dev target. Slices 2/3/5 are live there: Gluetun owns the `bbc` namespace, `radiobox-bbc-chromium.service` joins it via Podman, resolver stays in root netns and connects over CDP at root `127.0.0.1:9222`, and `radiobox-orchestrator.service` runs as a Quadlet-managed container in root netns with host networking.
- **No Pi hardware yet.** The VM now mirrors the target split more closely, but the orchestrator and the final audio output still live on the laptop side.
- The laptop CLI is now a thin HTTP client (`RADIOBOX_ORCHESTRATOR_URL`), while orchestration runs in the VM container. On Lima qemu guests that expose `/dev/snd/controlC0`, provisioning sets `RADIOBOX_PLAYBACK_TARGET=local` and mounts `/dev/snd` into the orchestrator container; `dry_run` remains the fallback for guests without ALSA hardware.
- Slices 3 and 4 are archived. Fastify, Chromium, Gluetun, and orchestrator are all Podman/Quadlet-managed; the Quadlet `.container` files in `deploy/satellite/quadlets/` are the canonical deploy unit.

## Running services

**resolver (Node, on the VM)** — Fastify in root netns + Playwright `connectOverCDP` to Chromium running in `radiobox-bbc-chromium.container`, which shares Gluetun’s `bbc` netns. CDP is bridged back into root at `127.0.0.1:9222` via the in-container relay plus Gluetun port-publish. On browser-session corruption or disconnect, resolver performs in-process CDP recovery via a `scheduleBrowserRecovery()` retry loop — no forced exit, Fastify stays alive through Chromium restarts. Endpoints:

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

Browser disconnect triggers the in-process `scheduleBrowserRecovery()` retry loop; Fastify remains running and returns a `503` until the browser session is restored. The Quadlet-managed `radiobox-resolver.container` is ordered after Chromium but only `Wants=` it, so a Gluetun-driven Chromium restart does not tear down the Fastify service.

**radiobox-orchestrator (Rust, on the VM)** — axum HTTP server running as `radiobox-orchestrator.service` (Quadlet), with tier routing, direct Tier 2 live-radio DASH resolution, browser-assisted on-demand resolution, and health/status endpoints. The laptop CLI now calls this HTTP surface over LAN (`RADIOBOX_ORCHESTRATOR_URL`).

**MCP HTTP surface (canonical)**
- `GET /health` → orchestrator + dependency health (`ollama`, `resolver`), always HTTP 200.
- `GET /mcp/tools` and `GET /mcp/tools/now_playing`.
- `POST /mcp/tools/play_live_radio`, `POST /mcp/tools/play_podcast`, `POST /mcp/tools/play_programme`, `POST /mcp/tools/search_bbc_sounds`, `POST /mcp/tools/playback_control`.
- `POST /listen`, `POST /say`, `POST /voice/warmup`.
- Tool/voice endpoints use a uniform envelope: `{ ok, tool, result, error }`.

CLI commands still exposed by the same binary:
- `radiobox play radio4`
- `radiobox play podcast in-our-time`
- `radiobox listen sounds/play-radio-4.wav` (voice pipeline: WAV → Ollama/Gemma → `ResolvedCommand` → resolve → playback)

**Playback target seam** — `RADIOBOX_PLAYBACK_TARGET` selects:
- `LocalMpv` — for BBC live `.mpd` URLs, fetches the init segment plus current `.m4s` audio fragments through `SOCKS_PROXY` and feeds them into `mpv` via stdin; for non-DASH URLs, still shells out to `mpv --no-video <url>` and adds an HTTP proxy only when direct access looks wrong.
- `VmMpv` — legacy `ssh $VM_SSH mpv …` into the VM.
- `DryRun` — HEAD-checks the URL but never spawns mpv. Exercised by the level-4 CI regression test.

**radiobox-voice (Rust)** — thin wrapper over Ollama's OpenAI-compat endpoint. Audio is sent as an `input_audio` content part with base64-encoded WAV. Thinking mode is a known issue (see gaps below).

## Content tiers — current status

- **Tier 1 (RSS)** — working. Rust fetches and parses.
- **Tier 2** — live radio now works via a deterministic BBC DASH MPD derived from the canonical station ID (`https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks/{station_id}.mpd`). On-demand still ends at MediaSelector, but the working path is now `version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:{playable_item_id}/format/json/cors/1` fetched from inside the browser session rather than a bare laptop-side HTTP client.
- **Tier 3 (browser)** — restored after slice 3. resolver searches `www.bbc.co.uk/sounds`, navigates to the Sounds play page inside the Chromium-in-`bbc` session, extracts the playable-item ID (`playable_item.id`), and hands that back to the browser-session MediaSelector fetch. The browser remains a resolver/control surface, not the final player.
- **Exclusives / session auth** — the old cookie-handoff sketch is no longer the preferred direction. The current slice-3 result reinforced the target shape: session-gated resolution belongs on the resolver/browser side of the VPN boundary, not as a cookie handoff back to the orchestrator.

## Repository structure

```
radiobox/
├── DESIGN.md                          # this file
├── CLAUDE.md                          # project conventions for Claude Code
├── Cargo.toml                         # Rust workspace root
│
├── crates/
│   ├── radiobox-common/               # shared types, config, station/programme mappings
│   ├── radiobox-orchestrator/         # axum HTTP + CLI, tier routing, playback
│   └── radiobox-voice/                # Ollama/Gemma wrapper, voice eval/helpers
│
├── resolver/                        # Node browser-control service (deploys to VM)
│   ├── src/
│   │   ├── index.ts                   # Fastify HTTP server
│   │   ├── browser.ts                 # Playwright lifecycle
│   │   ├── playback.ts                # Playback verbs + canonical state mapping
│   │   ├── auth.ts                    # BBC ID session storage
│   │   ├── health.ts                  # Status/health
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

- **No Pi.** The active runtime is VM-centric, but still operated from the laptop CLI rather than collapsed onto a single Pi device.
- **Orchestrator host-placement gap (VM vs Pi) remains only at hardware level.** The orchestrator now runs on the VM alongside resolver; the remaining move is VM → Pi.
- **Fastify, browser, and orchestrator runtimes are now containerised.** The remaining topology delta versus target is hardware (VM instead of Pi) plus final playback-device alignment.
- **Cross-netns control is still TCP/CDP over the Gluetun port-map.** Target state is unix-socket-only IPC between orchestrator and resolver.
- **Resolution is still split across services.** resolver still owns browser/session-driven search and metadata extraction, while orchestrator still owns tier routing and playback dispatch. Slice 6/7 collapse this into the target resolver-owned playback contract.
- **Local live-radio playback still has a dev-only workaround.** The laptop's Homebrew ffmpeg/mpv build lacks DASH demux support, so `LocalMpv` streams the init segment plus live `.m4s` fragments through SOCKS and feeds them into `mpv` via stdin. Slice 7 should retire this seam by moving playback fully into the resolver-side player.
- **VM Chromium can't decode BBC HLS** — only relevant because the legacy in-browser-playback path still exists.
- **No wake-word loop.** `radiobox listen …` takes a WAV file, not a live mic.
- **MCP server surface is implemented for the current six-tool contract.** Remaining work is around future auth/versioning hardening, not core endpoint coverage.
- **Ollama OpenAI-compat endpoint reasoning:** no confirmed equivalent of `"think": false` from `/api/chat`. Reasoning tokens add ~150 tokens of generation per call, blowing the latency budget.
- **Gemma 4 audio-encoder accuracy** on real mic input (room noise, accents, far-field) untested; only clean macOS `say` TTS has been smoke-tested.
- **Widevine DRM behaviour** in headless Chromium on ARM Linux unverified (relevant for some on-demand content; live radio is unaffected).

---

# Open Questions

### Q1 (spike) — Dev VM audio default and fallback
Resolved. The Lima qemu audio spike validated guest-local ALSA in the canonical dev VM: QEMU's `audio.device: coreaudio` passthrough exposes a `snd_hda_intel` card to the guest, and `mpv --ao=alsa` plays audibly through the host's CoreAudio sink. Provisioning now (a) sets VM playback to local when ALSA is present, (b) wires `/dev/snd` into the orchestrator and resolver containers, and (c) adds the guest login user to the `audio` group so non-root processes can open `/dev/snd/*` (without this, `aplay -l` and `mpv --ao=alsa` fail with "cannot find card '0'" even though the kernel sees the device). For non-qemu guests that do not expose ALSA, provisioning falls back to `dry_run` so resolution and orchestration can still be exercised without speaker output.
