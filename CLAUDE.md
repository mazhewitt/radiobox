# Radiobox

Voice-controlled BBC audio player. See DESIGN.md for full architecture.

## Tech stack

- **Rust** (axum, reqwest, tokio) — orchestrator + MCP server on Mac Studio
- **Node/TypeScript** (Playwright, Fastify) — browser-control service on Linux VM
- **Python** (OpenWakeWord) — wake word detection on Raspberry Pi

## Repository layout

- `crates/` — Rust workspace: orchestrator, tiers, voice, audio, common
- `vm-service/` — Node browser-control service (deploys to VM via rsync)
- `satellite/` — Python wake word + audio bridge (deploys to Pi)
- `openspec/specs/` — centralised specs describing system capabilities
- `deploy/` — provisioning and deployment scripts per target

## Conventions

- Specs describe user-facing capabilities, not implementation components
- Rust crates are split by dependency tree for incremental build speed
- Two languages with a clear boundary: Rust on Mac Studio, Node on VM
- Browser automation uses the accessibility tree (ARIA roles), never CSS selectors
- Content access prefers the simplest tier that works (RSS > API > browser)

## Development environment

- Development happens on a MacBook laptop, not the Mac Studio (which is the deployment target for the brain)
- The VM runs on the Mac Studio — deployment is via rsync/scp over LAN
- When testing anything that requires a UK IP (Tier 2 API calls, Tier 3 browser automation, BBC Sounds playback), remind the user to turn on the UK VPN in the VM before proceeding
- If using NordVPN in the VM, enable LAN discovery before connecting (`nordvpn set lan-discovery enable`) to keep SSH/LAN access after VPN connect

## Current phase

Phase 2: Browser control service (vm-service) + Rust orchestrator skeleton (crates/).
Phase 1 (VM + VPN + browser) is complete.
