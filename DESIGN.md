# Project Radiobox

A voice-controlled BBC audio player, built from open-source components and commodity hardware, replacing an Amazon Echo.

## Goals

- Voice-activated playback of BBC live radio, podcasts, and on-demand content
- Runs entirely on local hardware (no cloud dependencies beyond BBC streams)
- Budget: 300 CHF for new hardware (excludes existing Mac Studio)
- Prioritise simplicity and stability over feature completeness

## Architecture overview

The system has three layers: a **hardware satellite** (always-on, handles mic/speaker/wake word), a **brain** (Mac Studio M1 32GB — inference, orchestration, stream control), and a **media VM** (lightweight Linux VM on the Mac Studio — VPN tunnel, browser, audio source).

Two languages, clear boundary: **Rust** for the orchestrator and MCP server on the Mac Studio, **Node** for the thin browser-control service on the VM.

```
┌─────────────────────────────────────────────────────┐
│  Room: Raspberry Pi 5 satellite                     │
│  ┌──────────┐  ┌──────────┐  ┌───────────────────┐ │
│  │ Mic array │  │ Speaker  │  │ OpenWakeWord      │ │
│  │ ReSpeaker │  │ (I2S/USB)│  │ (always listening)│ │
│  └──────────┘  └──────────┘  └───────────────────┘ │
│        │              ▲              │               │
│        │              │              │ wake detected  │
│        │     audio in │              ▼               │
│        │     (PulseAudio/Snapcast)   Stream audio    │
│        │              │              to Mac Studio    │
└────────│──────────────│──────────────│───────────────┘
         │              │              │
         │   LAN        │              │
         │              │              │
┌────────▼──────────────│──────────────▼───────────────┐
│  Mac Studio (brain) — Rust                           │
│                       │                              │
│  ┌─────────────────┐  │  ┌─────────────────────────┐ │
│  │ Whisper STT     │  │  │ Intent parser           │ │
│  │ (whisper-rs)    │  │  │ (Ollama / Qwen ~30B)    │ │
│  └────────┬────────┘  │  └────────────┬────────────┘ │
│           │ text      │               │ command      │
│           ▼           │               ▼              │
│  ┌─────────────────────────────────────────────────┐ │
│  │ Orchestrator + MCP server (Rust / axum)         │ │
│  │ Tier 1: RSS fetch (reqwest)                     │ │
│  │ Tier 2: BBC RMS/MediaSelector API (reqwest)     │ │
│  │ Tier 3: delegates to VM browser service ──────┐ │ │
│  └───────────────────────────────────────────────│─┘ │
│                                                  │   │
│  ┌───────────────────────────────────────────────▼─┐ │
│  │ UTM VM (Debian ARM, lightweight) — Node         │ │
│  │ ┌────────────┐  ┌─────────────┐  ┌───────────┐ │ │
│  │ │ WireGuard  │  │ Chromium    │  │ PulseAudio│ │ │
│  │ │ (UK VPN)   │  │ (headless)  │  │ net sink  │ │ │
│  │ └────────────┘  └──────▲──────┘  └───────────┘ │ │
│  │                        │                        │ │
│  │ ┌──────────────────────┴──────────────────────┐ │ │
│  │ │ Browser control service (Node / Playwright) │ │ │
│  │ │ HTTP API — accepts commands from orchestrator│ │ │
│  │ │ Drives browser via a11y tree / getByRole()  │ │ │
│  │ └────────────────────────────────────────────-┘ │ │
│  └─────────────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────┘
```

## Language choices

| Component | Language | Rationale |
|-----------|----------|-----------|
| Orchestrator + MCP server | **Rust** (axum) | Long-running reliability, single binary, no dependency rot, already the primary development language |
| Tier 1+2 API clients | **Rust** (reqwest) | Just HTTP — no browser needed, runs on Mac Studio |
| Browser control service | **Node** (Playwright) | Playwright's Node binding is the canonical implementation; Python/Rust bindings are wrappers. The a11y tree features (`ariaSnapshot()`, `getByRole()`) are most current and reliable in Node. Service is small (~200–300 lines), isolated to VM. |
| Wake word / STT / TTS | TBD | Rust bindings exist for whisper.cpp (`whisper-rs`). Piper has C bindings wrappable via FFI. OpenWakeWord is Python — may stay Python on the Pi where it's the only process. |

## Development and deployment model

**Develop on macOS (laptop or Mac Studio), deploy to VM.**

The Mac Studio hosts the git repo, the Rust workspace, and Claude Code. The VM is a thin deployment target — it receives the built Node service and runs it. The VM should stay lean.

```
macOS (development)              VM (runtime)
┌─────────────────────┐         ┌─────────────────────────┐
│ Git repo            │         │ WireGuard VPN (to UK)   │
│ Rust workspace      │  deploy │ Chromium (headless)     │
│ Claude Code         │────────▶│ Node browser-control svc│
│ npm (for VM svc)    │   scp/  │ PulseAudio              │
│                     │   rsync │                         │
│ Playwright tests    │────────▶│ CDP port 9222 exposed   │
│ (connect to VM CDP) │  TCP    │                         │
└─────────────────────┘         └─────────────────────────┘
```

For Phase 2 development, Playwright on macOS connects to the VM's Chromium over CDP. In practice, Playwright's headless shell may bind CDP to localhost inside the VM, so use an SSH tunnel:

```bash
ssh -L 9222:127.0.0.1:9222 <vm-user>@<vm-ip>
```

Then connect from macOS with `browser.connectOverCDP("http://127.0.0.1:9222")`, allowing interactive exploration of the BBC Sounds a11y tree without needing dev tooling on the VM.

## Content access tiers

Not all BBC content requires the same access method. The system uses three tiers, preferring the simplest that works.

### Tier 1: RSS feeds (podcasts)

No VPN required. No browser. No authentication. Handled by the Rust orchestrator directly.

BBC publishes standard podcast RSS feeds at a predictable URL:
```
https://podcasts.files.bbci.co.uk/{programme_id}.rss
```

The programme ID is visible in any BBC programme URL (e.g. `bbc.co.uk/programmes/b006qykl` → In Our Time). Audio files are plain MP3/AAC on CDN — fetch and play with any HTTP client + audio player.

**Limitation:** "BBC Sounds Exclusive" podcasts have no RSS feed and require Tier 3.

### Tier 2: RMS / MediaSelector APIs (live radio, some on-demand)

Requires VPN (geo-restricted to UK). No browser needed. Handled by the Rust orchestrator (HTTP requests routed through the VM's VPN, or via a SOCKS proxy exposed by the VM).

The BBC's Radio & Music Services (RMS) API and the Open MediaSelector API provide programmatic access to live radio streams and some on-demand audio. Key endpoints:

| Endpoint | Purpose |
|----------|---------|
| `rms.api.bbc.co.uk/v2/my/experience/inline/listen` | Live radio station listings |
| `rms.api.bbc.co.uk/v2/my/experience/inline/search?q={query}` | Search programmes |
| `open.live.bbc.co.uk/mediaselector/6/select/version/2.0/format/json/mediaset/mobile-phone-main/vpid/{VPID}` | Resolve programme to HLS stream URL |

These are the same APIs used by the BBC Sounds Android app and the Music Assistant BBC Sounds provider. A spoofed user agent (BBC Sounds Android app string) is needed. Returns HLS or MPEG-DASH stream URLs playable by `mpv`, `ffmpeg`, or VLC.

### Tier 3: Browser automation via accessibility tree (full BBC Sounds)

Requires VPN + headless browser in VM. Handled by the Node browser-control service. Used for BBC Sounds exclusives, personalised recommendations, or any content not reachable via Tiers 1–2.

A headless Chromium instance runs inside the Linux VM (behind VPN). Rather than using brittle CSS selectors or DOM scraping, the system interacts with BBC Sounds through the **accessibility tree** — the same semantic interface used by screen readers.

**Why the accessibility tree:**
- The BBC has legal obligations (Equality Act 2010, WCAG 2.1 AA) to maintain a robust accessibility layer — this is infrastructure they *must* keep working
- ARIA roles and accessible names (`button "Play BBC Radio 4"`) are far more stable than CSS class names or DOM structure
- The a11y tree is compact (much smaller than raw DOM), making it efficient to pass to a local LLM for interpretation
- Playwright has first-class support via `getByRole()` locators and `ariaSnapshot()` for dumping the tree as YAML

**Interaction pattern:**
1. Playwright navigates to BBC Sounds in the VM
2. Dump the relevant section's accessibility tree via `locator.ariaSnapshot()`
3. For novel requests, pass the YAML tree to the local LLM to identify the correct element
4. Playwright interacts using `getByRole('button', { name: ... })` style locators
5. Common actions are cached as direct role/name patterns (no LLM round-trip needed)

**Example a11y-based interaction (Node):**
```javascript
// Stable: uses ARIA role + accessible name
await page.getByRole('button', { name: /Play.*Radio 4/ }).click();

// vs. brittle: uses CSS class that could change any time
await page.click('.playback-btn__icon--play');  // DON'T DO THIS
```

## Browser control service API (Node, on VM)

The Node service on the VM exposes a simple HTTP API consumed by the Rust orchestrator.

```
POST /navigate     { "url": "https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm" }
POST /snapshot     { "selector": "main" }          → returns YAML a11y tree
POST /action       { "role": "button", "name": "Play" }
POST /search       { "query": "desert island discs" } → navigates + returns results as a11y tree
GET  /status                                        → playback state, current URL, page title
POST /evaluate     { "script": "..." }              → escape hatch for edge cases
```

This is the **only** component that depends on Playwright and the browser. Everything else talks to it over HTTP.

## Audio routing

Audio from the VM (BBC streams playing in Chromium or mpv) needs to reach the Pi satellite speaker.

**Primary approach: PulseAudio network streaming**
- VM runs PulseAudio, configured to stream to a network sink
- Pi runs PulseAudio as a network sink receiver, outputting to its local speaker
- Low latency on LAN, well-supported, minimal configuration

**Alternative: Snapcast**
- Purpose-built for synchronised multi-room audio
- VM runs Snapcast server, Pi runs Snapcast client
- Better if expanding to multiple room satellites later

**For Tier 1/2 content (no browser):** Audio playback is triggered from the orchestrator but the actual stream is played inside the VM (where the VPN routes traffic). The orchestrator tells the VM to start `mpv` with the resolved stream URL, and PulseAudio handles getting the audio to the Pi.

## Voice pipeline

```
Mic → OpenWakeWord (on Pi) → audio stream to Mac Studio
  → whisper-rs STT → text
  → intent parser (Ollama / Qwen) → structured command
  → orchestrator → selects tier + executes
  → audio streams back to Pi speaker
```

### Wake word detection
- **OpenWakeWord** running on the Pi — open source, trainable custom wake words, low CPU
- Runs continuously; only streams audio to Mac Studio after wake word detected
- Python-based — acceptable on Pi where it's the sole long-running process

### Speech-to-text
- **whisper-rs** (Rust bindings to whisper.cpp) on Mac Studio
- Model: `large-v3` — fits comfortably in 32GB unified memory
- Receives audio over LAN (WebSocket or TCP) from Pi after wake

### Intent parsing
- Local LLM via **Ollama** on Mac Studio
- Model: Qwen3 ~30B (Q4/Q5 quantised) or similar
- Parses transcribed text into structured commands:
  ```json
  {
    "action": "play",
    "content_type": "live_radio",
    "station": "bbc_radio_fourfm"
  }
  ```
- Simple commands (play/pause/volume) can be handled by pattern matching without LLM

### Text-to-speech
- **Piper TTS** on Mac Studio — fast, local, decent quality
- Response audio streamed back to Pi speaker

## MCP server (Rust, on Mac Studio)

Expose BBC audio control as an MCP (Model Context Protocol) server, enabling integration with Claude, local agents, or other MCP-aware tools. Implemented in the Rust orchestrator using axum.

**Proposed tools:**

| Tool | Description |
|------|-------------|
| `play_live_radio` | Play a BBC live radio station by name or ID |
| `play_podcast` | Play latest (or specific) episode of a BBC podcast |
| `play_programme` | Play an on-demand programme by name or ID |
| `search_bbc_sounds` | Search BBC Sounds catalogue |
| `playback_control` | Pause, resume, stop, adjust volume |
| `now_playing` | Return current playback status |

The MCP server acts as the interface between the intent parser and the three content tiers.

## Repository structure

```
radiobox/
├── DESIGN.md                       # This file
├── CLAUDE.md                       # Project conventions for Claude Code
├── Cargo.toml                      # Rust workspace root
│
├── crates/
│   ├── radiobox-orchestrator/      # Brain: axum HTTP + MCP server, tier routing
│   ├── radiobox-tiers/             # Content access: RSS, BBC API, VM bridge
│   ├── radiobox-voice/             # STT (whisper-rs), intent parsing (Ollama), TTS (Piper)
│   ├── radiobox-audio/             # Audio routing: PulseAudio/Snapcast control
│   └── radiobox-common/            # Shared types, config, station mappings, error types
│
├── vm-service/                     # Node browser-control service (deploys to VM)
│   ├── package.json
│   ├── tsconfig.json
│   └── src/
│       ├── index.ts                # HTTP server (Fastify)
│       ├── browser.ts              # Playwright browser lifecycle
│       ├── actions.ts              # Navigate, snapshot, click by role
│       └── health.ts               # Status/health endpoint
│
├── satellite/                      # Pi: wake word + audio I/O (Python)
│   ├── pyproject.toml
│   └── src/
│       ├── wakeword.py             # OpenWakeWord listener
│       └── audio_bridge.py         # Mic stream to Mac Studio, speaker sink
│
├── openspec/                       # Centralised specs (above service boundaries)
│   ├── config.yaml
│   ├── specs/
│   │   ├── live-radio/             # Playing BBC live radio stations
│   │   ├── podcasts/               # Playing BBC podcasts (RSS + exclusives)
│   │   ├── on-demand/              # Playing on-demand programmes
│   │   ├── playback-control/       # Pause, resume, stop, volume, now-playing
│   │   ├── search/                 # Searching BBC Sounds catalogue
│   │   ├── voice-pipeline/         # Wake word → STT → intent → command
│   │   ├── browser-control/        # VM service HTTP API contract
│   │   ├── audio-routing/          # Audio from VM to satellite speaker
│   │   ├── content-resolution/     # Tier selection logic and fallbacks
│   │   └── mcp-server/             # MCP tool interface
│   └── changes/
│       └── archive/
│
├── deploy/
│   ├── vm/
│   │   ├── setup.sh                # One-time VM provisioning
│   │   ├── deploy.sh               # rsync + restart
│   │   └── wireguard.conf.example
│   └── satellite/
│       ├── setup.sh                # Pi provisioning
│       └── deploy.sh
│
├── tests/
│   └── integration/                # Cross-boundary integration tests
│
└── docs/
    └── adr/                        # Architecture decision records
```

### Monorepo rationale

**Rust crates are split by dependency tree, not by DESIGN.md section.** The orchestrator is a thin router; the heavy logic (tier access, voice pipeline, audio routing) lives in separate crates for faster incremental builds and optional feature gating. In early phases, `radiobox-voice` and `radiobox-audio` don't need to exist yet.

**Specs are centralised** in `openspec/specs/`, not colocated in service directories. Most capabilities (e.g. "play live radio") cross service boundaries — the orchestrator, VM service, and audio routing all participate. Centralised specs describe what the system does; each service implements its slice.

**`satellite/` is a top-level directory** because the Pi's Python code is a distinct deployment target with its own dependency management, unrelated to the Rust workspace or Node service.

## Hardware bill of materials

Target budget: 300 CHF. All hardware is for the satellite — the Mac Studio is existing.

| Component | Purpose | Est. CHF |
|-----------|---------|----------|
| Raspberry Pi 5 (4GB) + PSU + case + SD | Satellite compute | 80–100 |
| ReSpeaker USB 4-Mic Array | Far-field voice pickup | 45–55 |
| Small powered speaker (I2S DAC or USB) | Audio output | 20–30 |
| Cabling, connectors, misc | — | 15–20 |
| **Total** | | **160–205** |

Remaining budget (~100–140 CHF) available for: second satellite, RISC-V experimentation board, or better speaker.

**Suppliers:** Digitec/Galaxus (Pi, accessories), Pi-Shop.ch, Mouser/Digikey Europe (ReSpeaker).

## Development phases

### Phase 1: Linux VM + VPN + browser ✅

Set up UTM VM with Debian ARM, WireGuard VPN to UK endpoint, Firefox/Chromium. Validate that BBC Sounds plays audio in the VM.

**Gate:** BBC Sounds plays live radio in the VM. **PASSED**

### Phase 2: Browser control service + a11y tree exploration ← CURRENT

Two parallel tracks:

**2a. Node browser-control service on VM**
- Set up Node + Playwright + TypeScript project in `vm-service/`
- Launch Chromium with `--remote-debugging-port=9222`
- Implement HTTP endpoints: `/navigate`, `/snapshot`, `/action`, `/status`
- Explore BBC Sounds accessibility tree structure, document stable role/name patterns
- Build reliable `play_live_radio` and `playback_control` commands

**2b. Rust orchestrator skeleton on Mac Studio**
- Set up Cargo workspace with `radiobox-orchestrator` and `radiobox-common`
- Implement Tier 1 (RSS fetch + parse) and Tier 2 (RMS API client) in Rust
- HTTP client to VM browser-control service for Tier 3
- Basic CLI for testing: `radiobox play radio4`, `radiobox play podcast in-our-time`

**Gate:** `radiobox play radio4` → orchestrator → VM service → BBC Sounds plays in VM.

### Phase 3: MCP server + intent parsing

Wrap the Rust orchestrator as an MCP server. Integrate with Ollama for natural language intent parsing. Add station/programme name resolution and fuzzy matching.

**Gate:** Natural language command → correct BBC Sounds playback.

### Phase 4: Audio streaming

Configure PulseAudio network streaming (or Snapcast) from VM to a remote speaker. Initially test with any networked speaker or a Pi.

**Gate:** Audio from VM plays through remote speaker over LAN.

### Phase 5: Hardware satellite

Assemble Pi 5 + mic array + speaker. Install OpenWakeWord, configure audio streaming to/from Mac Studio, integrate with orchestrator.

**Gate:** Voice command → BBC Sounds → room speaker, end-to-end.

## Key technical decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Orchestrator language | Rust (axum) | Long-running reliability, single binary, no dependency rot |
| VM browser service language | Node (Playwright) | Canonical Playwright binding, best a11y tree support, small service |
| Browser automation strategy | Accessibility tree (ARIA roles) | Legally mandated stability, semantic, compact for LLM |
| VM platform | UTM (Apple Virtualization.framework) | Free, native ARM, minimal overhead |
| VPN | WireGuard | Fast, simple, kernel-level on Linux |
| STT | whisper-rs (whisper.cpp) | Rust-native, best accuracy at large-v3, fits M1 32GB |
| Local LLM | Qwen3 ~30B via Ollama | Good reasoning, fits memory budget |
| Wake word | OpenWakeWord | Open source, trainable, low CPU (Python OK on Pi) |
| TTS | Piper | Fast, local, decent quality |
| Audio streaming | PulseAudio network sink | Simple, low latency, well-supported |

## Open questions

- **Widevine DRM**: BBC Sounds uses Widevine for some on-demand content. Live radio streams are generally fine. Need to verify Widevine support in headless Chromium on ARM Linux in UTM.
- **BBC Sounds international shutdown**: BBC announced in Feb 2025 that international access would be removed. With a UK VPN this shouldn't matter, but worth monitoring.
- **Tier 2 VPN routing**: The Rust orchestrator runs on macOS but Tier 2 API calls need to appear from a UK IP. Options: route specific requests through a SOCKS proxy exposed by the VM, or run the API calls inside the VM via the Node service. Needs investigation.
- **RISC-V satellite**: Could replace or complement the Pi as a second-phase experiment. Milk-V Mars (StarFive JH7110) has Pi-compatible GPIO but driver support for audio HATs is immature.
- **Multi-room**: If expanding beyond one satellite, Snapcast may be preferred over PulseAudio for synchronised playback.
