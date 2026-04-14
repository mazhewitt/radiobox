## Why

Phase 2a of Radiobox requires a browser-control service running on the Linux VM that can drive BBC Sounds via Playwright and the accessibility tree. This is the foundational component for Tier 3 content access — BBC Sounds exclusives, personalised recommendations, and any content not reachable via RSS or the BBC API. Without it, the Rust orchestrator has no way to interact with the full BBC Sounds catalogue.

## What Changes

- New Node/TypeScript HTTP service (`vm-service/`) that wraps Playwright browser automation
- Launches and manages a headless Chromium instance behind the VM's UK VPN
- Exposes a simple REST API for the Rust orchestrator to consume: navigate, snapshot the a11y tree, perform actions by ARIA role, check playback status
- All browser interaction uses accessibility tree locators (`getByRole`, `ariaSnapshot`) — no CSS selectors
- Handles BBC ID login (email/password) and persists session cookies across browser restarts
- Automated integration test suite (Vitest) that validates the HTTP API against the running service in the VM

## Capabilities

### New Capabilities

- `browser-control`: HTTP API contract for the VM browser-control service — navigation, a11y tree snapshots, role-based actions, playback status, and health checks

### Modified Capabilities

(none — no existing specs yet)

## Impact

- **New directory**: `vm-service/` with Node, TypeScript, Playwright, and Fastify dependencies
- **Deployment target**: Linux VM (UTM Debian ARM) — service deployed via rsync from laptop
- **Network**: Chromium exposes CDP on port 9222 for development; Fastify listens on a port for orchestrator HTTP calls
- **Content tier**: Enables Tier 3 (browser automation via a11y tree). Requires UK VPN active in the VM.
- **Dependencies**: Node 20+, Playwright (with Chromium), Fastify, TypeScript, Vitest
- **Credentials**: BBC ID email/password stored outside the repo (environment variables or dotenv), never committed
