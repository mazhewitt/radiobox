## Why

The VM service currently mixes infrastructure readiness (VPN connectivity, browser process lifecycle) with application state (authentication, playback). This conflation makes it difficult for the orchestrator to reason about failure modes: a "down" status could mean the VPN is unavailable, the browser crashed, or playback failed — each requiring a different recovery strategy. Splitting them clarifies the contract and improves diagnostics during Phase 2.

## What Changes

- Split vm-service HTTP surface into two distinct concerns:
  - **`/health`** — infrastructure readiness: VPN up, connected to UK, browser process running.
  - **`/status`** — application state: session (authenticated + email), page (url + title), playback (canonical state shape).
- **Delete `/vm/vpn-readiness`** and the `check_vm_vpn_readiness` / `VmVpnReadiness` legacy types in Rust. The vm-vpn-readiness capability is subsumed by vm-service-health; there is no deployed consumer, so no shim is kept.
- **Drop `browser.binary { path, version }`** from `/health` — no consumer uses the diagnostic fields, and they can be recovered from the service log if needed.
- **Surface the VPN `reason` field** (`check_timeout` / `check_failed`) on `/health` and in the Rust `VpnHealth` struct so operators can distinguish a failing VPN check from a clean "disconnected" signal.
- **Stop silently reporting `playback: idle` on `/status` when the browser is down**: return HTTP 503 if `getPage()` fails, and surface `{ state: "error", error: "..." }` when the playback probe throws.
- **Remove redundant health checks in `tier3_browser::play_live_radio` / `search`**: the orchestrator already gates Tier 3 on `/health` in `resolve.rs`, so the downstream functions assume the caller has verified readiness.
- **Gate Tier 3 on both `vpn.connected` AND `browser.running`** in `resolve.rs`, with Tier 1 fallback when either is unavailable.

## Capabilities

### New Capabilities

- `vm-service-health`: `/health` endpoint reporting VPN connectivity and browser process readiness. Supersedes the now-deleted `vm-vpn-readiness` capability.

### Modified Capabilities

- `browser-control`: `/status` now carries session/page/playback only; infrastructure moved to `/health`. `/status` returns 503 when the browser is unavailable.
- `content-resolution`: Tier 2 / Tier 3 gating now consults `/health` instead of `/vm/vpn-readiness`.

### Removed Capabilities

- `vm-vpn-readiness`: endpoint and spec removed. Functionality fully replaced by `/health`.

## Impact

- **VM service (Node)**: `/health` endpoint in place; `/status` refactored and now 503s on browser unavailability; `/vm/vpn-readiness` removed.
- **Orchestrator (Rust)**: `resolve.rs` calls `check_vm_health` and gates Tier 3 on both VPN and browser flags. Redundant downstream health calls removed. `cmd_status` reports infra via `/health` and app state via `/status` separately.
- **Specs**: `openspec/specs/vm-vpn-readiness/` deleted. `browser-control` and `content-resolution` specs re-anchored to `/health`. New `vm-service-health` capability formalizes the shape (no `binary` field; includes optional `reason`).
- **Deploy**: `deploy/vm/smoke-test.sh` now probes `/health` instead of `/vm/vpn-readiness`.
- **Docs**: `DESIGN.md` and `vm-service/README.md` updated; no `/vm/vpn-readiness` references remain.
