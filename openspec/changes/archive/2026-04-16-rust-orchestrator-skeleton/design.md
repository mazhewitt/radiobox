## Context

Phase 2a delivered the vm-service — a Node HTTP API on the VM that drives BBC Sounds via Playwright. Phase 2b builds the Rust orchestrator on the Mac Studio side: a CLI binary that resolves content requests across three tiers and plays audio.

The orchestrator lives in `crates/` as a Cargo workspace. It's the only Rust code in the project so far.

## Goals / Non-Goals

**Goals:**

- CLI binary that accepts commands like `radiobox play radio4` and resolves them to playable audio
- Three content tiers, tried in order: RSS → BBC API → vm-service browser
- Tier 2 API calls routed through an SSH SOCKS5 proxy for UK IP
- Station/programme name resolution (human names → BBC IDs)
- Clear error reporting when a tier fails and falls back

**Non-Goals:**

- axum HTTP server or MCP server — that's Phase 3
- Voice pipeline integration — Phase 3+
- Audio routing to satellite speaker — Phase 4
- Playback management (pause, resume, volume) — useful but not needed for the phase gate
- Caching or persistence of resolved URLs
- Automatic SSH tunnel management — user opens `ssh -D 1080` manually for now

## Decisions

### Two crates to start: orchestrator + common

`radiobox-orchestrator` is the binary crate with the CLI, tier clients, and tier selection logic. `radiobox-common` holds shared types (station mappings, BBC IDs, content types, error types) that later crates will also need.

Not splitting tiers into a separate crate yet. The tier logic is the core of the orchestrator right now — extracting it adds indirection without build-time benefit while there's only one downstream consumer. Split when `radiobox-voice` or `radiobox-audio` crates appear and need tier access.

### reqwest with SOCKS5 for Tier 2

The VM runs WireGuard to a UK endpoint. SSH to the VM gives us a SOCKS5 proxy for free:

```
ssh -D 1080 -N user@vm-ip
```

reqwest supports SOCKS5 natively via the `socks` feature flag:

```rust
let uk_client = reqwest::Client::builder()
    .proxy(reqwest::Proxy::all("socks5h://127.0.0.1:1080")?)
    .build()?;
```

Two reqwest clients: a plain one for Tier 1 (RSS, no geo-restriction) and a proxied one for Tier 2 (BBC API, UK IP required). Tier 3 calls go to the vm-service on the LAN — no proxy needed.

The `h` in `socks5h` means DNS resolution happens on the proxy side (in the VM), which matters — BBC API hostnames should resolve from the UK.

### Tier selection: try in order, fail forward

For a given content request, the orchestrator picks the simplest tier that can handle it:

```
live radio  → Tier 2 (API) → Tier 3 (browser) → error
podcast     → Tier 1 (RSS) → Tier 3 (browser) → error
on-demand   → Tier 2 (API) → Tier 3 (browser) → error
```

Tier selection is a function of content type, not a general retry mechanism. If Tier 2 returns a geo-block error, fall back to Tier 3. If Tier 2 returns a 404 (programme doesn't exist), don't fall back — it won't exist in Tier 3 either.

### Playback via vm-service or mpv-over-SSH

Two playback paths depending on the tier that resolved the content:

- **Tier 1/2** resolve to a stream URL (MP3 or HLS). The orchestrator tells the VM to play it with `mpv` via SSH, so audio goes through the VM's PulseAudio (which will eventually route to the Pi). Alternatively, POST the URL to a new vm-service endpoint — but `ssh vm mpv <url>` is simpler for now.
- **Tier 3** uses the browser — the vm-service navigates to BBC Sounds and clicks play. Audio plays in Chromium.

For the phase gate, both paths result in audio playing in the VM. The distinction matters later for audio routing (Phase 4).

### clap for CLI

clap gives us subcommands and argument parsing with minimal boilerplate:

```
radiobox play radio4
radiobox play podcast in-our-time
radiobox play podcast in-our-time --episode latest
radiobox status
```

No interactive mode, no REPL. Just fire-and-forget commands for testing.

### Station mappings in radiobox-common

A static mapping of human-friendly names to BBC identifiers:

```rust
"radio4" | "radio 4" | "r4" → "bbc_radio_fourfm"
"radio2" | "radio 2" | "r2" → "bbc_radio_two"
"6music" | "6 music"        → "bbc_6music"
```

And known podcast slugs:

```rust
"in-our-time" | "iot" → "b006qykl"
"desert-island-discs"  → "b006qnmr"
```

Hard-coded to start. A config file or fuzzy search can come later — for now the gate test only needs `radio4`.

### feed-rs for RSS parsing

feed-rs handles RSS and Atom feeds, extracts enclosures (audio URLs), and is well-maintained. Simpler than hand-parsing XML with quick-xml for podcast feeds.

### Configuration via environment variables

```
VM_SERVICE_URL=http://192.168.64.4:3000   # vm-service base URL
SOCKS_PROXY=socks5h://127.0.0.1:1080      # SSH SOCKS tunnel (Tier 2)
VM_SSH=user@192.168.64.4                   # for mpv playback over SSH
```

Loaded from `.env` in the workspace root (gitignored). No config file parsing — env vars are sufficient for a solo developer.

## Risks / Trade-offs

**SOCKS proxy must be running** → Tier 2 calls fail if the SSH tunnel isn't open. This is fine for development (you open it when you need it). The CLI should give a clear error ("SOCKS proxy not reachable — is the SSH tunnel running?") rather than a cryptic connection refused.

**BBC API stability** → The RMS/MediaSelector endpoints are undocumented internal APIs. They could change. → Mitigation: Tier 3 browser fallback exists for exactly this reason. Log the API responses during development to build up knowledge of the response shapes.

**mpv-over-SSH is a hack** → Running `mpv` via SSH works but it's not robust (no error handling, no playback state). → Acceptable for Phase 2. Phase 4 introduces proper audio routing. The vm-service could also gain a `/play-url` endpoint if the SSH approach proves too fragile.

**feed-rs dependency weight** → feed-rs pulls in xml-rs and a few other crates. The alternative is reqwest + quick-xml for a lighter dependency tree. → feed-rs is fine; build time for a new workspace is dominated by reqwest + tokio anyway.
