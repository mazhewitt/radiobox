# Implementation Tasks

## 1. VM Service — `/health` Endpoint

- [x] 1.1 Create `vm-service/src/routes/health.ts` with `/health` GET handler
- [x] 1.2 Implement VPN status query (reuse existing `vm-vpn-readiness` logic or HTTP call)
- [x] 1.3 Implement browser process status check (query Playwright context alive state)
- [x] 1.4 Add 2-second cache for VPN status with timestamp tracking
- [x] 1.5 Build response shape: `{ vpn: { connected, detected_country, last_check }, browser: { running, reason?, binary: { path, version } } }`
- [x] 1.6 Add `/health` route to main Express router (vm-service/src/index.ts)
- [x] 1.7 Test `/health` endpoint with VPN up and down scenarios

## 2. VM Service — Refactor `/status` Endpoint

- [x] 2.1 Remove VPN and browser process fields from existing `/status` response
- [x] 2.2 Keep session (authenticated, email), page (url, title), and playback fields
- [x] 2.3 Ensure playback state evaluation returns canonical shape (state, mediaTime, duration, source, error fields as per spec)
- [x] 2.4 Test `/status` endpoint with various browser and playback states

## 3. Update Specifications

- [x] 3.1 Merge delta spec files into main browser-control spec (replace "Report service and playback status" requirement in `openspec/specs/browser-control/spec.md`)
- [x] 3.2 Create new main vm-service-health spec at `openspec/specs/vm-service-health/spec.md`
- [x] 3.3 Verify spec scenarios are testable and match implementation shape

## 4. Orchestrator Integration

- [x] 4.1 Add `/health` endpoint call before delegating browser operations in orchestrator
- [x] 4.2 Implement fallback logic: if `vpn.connected === false`, use Tier 1/2; if `browser.running === false`, skip browser ops
- [x] 4.3 Add optional caching of health status (e.g., 5-second TTL) to reduce request frequency
- [x] 4.4 Update any existing health-check logic to use new endpoint shape

## 5. Testing & Integration

- [x] 5.1 Manually test orchestrator → vm-service flow with VPN up/down scenarios
- [x] 5.2 Verify fallback routing (Tier 3 → Tier 1 when VPN down)
- [x] 5.3 Test browser process crash recovery (browser down, then restart)
- [x] 5.4 Document any breaking changes in CHANGELOG or deployment notes

## 6. Post-review cleanup (clean-break, no backward-compat shims)

- [x] 6.1 Delete `/vm/vpn-readiness` endpoint from `vm-service/src/index.ts`
- [x] 6.2 Remove `VmVpnReadiness` struct and `check_vm_vpn_readiness` function from `crates/radiobox-orchestrator/src/tier3_browser.rs`
- [x] 6.3 Drop `browser.binary` field from `ServiceHealth` (Node) and `BrowserHealth` (Rust) — no consumer
- [x] 6.4 Add `vpn.reason` field to Rust `VpnHealth` so `check_timeout` / `check_failed` is not silently dropped
- [x] 6.5 Remove redundant `check_vm_health()` calls inside `tier3_browser::play_live_radio` / `search` (resolve.rs already gates)
- [x] 6.6 Update `resolve.rs` to gate Tier 3 on both `vpn.connected` AND `browser.running`
- [x] 6.7 Replace silent `{ state: 'idle' }` fallback in `/status` with HTTP 503 on browser unavailability and `{ state: 'error', error }` on playback probe failure
- [x] 6.8 Rewrite `check_status` in Rust for the new `/status` shape (session/page/playback) and split `cmd_status` into `/health` + `/status` reads
- [x] 6.9 Delete `openspec/specs/vm-vpn-readiness/` (capability fully subsumed by `vm-service-health`)
- [x] 6.10 Update `openspec/specs/browser-control/spec.md` and `openspec/specs/content-resolution/spec.md` to reference `/health`; add `/status` 503 + probe-error scenarios
- [x] 6.11 Update `deploy/vm/smoke-test.sh` to probe `/health`
- [x] 6.12 Update `vm-service/README.md` and `DESIGN.md` to reflect the final `/health` + `/status` split and remove all `/vm/vpn-readiness` references
- [x] 6.13 Update `vm-service/tests/unit/routes.test.ts` and the orchestrator `level0_vm_service` / `level3_cli` integration tests to the new shape; drop tests of the removed endpoint
