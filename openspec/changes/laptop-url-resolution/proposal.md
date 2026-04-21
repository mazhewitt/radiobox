## Why

Phase 2 has a selectable local playback target, but the URL producers feeding it are still blocked for core BBC paths. Live radio resolution via the current Tier 2 MediaSelector flow returns `selectionunavailable`, and Tier 3 still couples playback to browser-side controls instead of deterministic URL extraction.

## What Changes

- Replace the current live-radio Tier 2 resolution path with a working URL resolution approach that can feed `LocalMpv` from the laptop path.
- Add a Tier 3 on-demand resolution flow that uses vm-service browser automation to resolve programme identifiers/stream metadata, then returns stream-ready data to the orchestrator.
- Add a spike gate to verify whether resolver identifiers are true MediaSelector VPIDs; if not, add explicit VPID extraction and enforce that contract.
- Keep VPN health-gated routing and explicit fallback behavior while updating tier decision outcomes for live radio and on-demand requests.
- Keep the live-radio path intentionally URL-first at resolver time, with playback pre-flight owning proxy/failure decisions for host-local playback.
- Narrow Tier 3 responsibility toward content resolution contracts needed for laptop-first playback progression in Phase 3 and Phase 4.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `content-resolution`: update tier resolution behavior for live radio and on-demand so Tier 2/Tier 3 produce usable URLs for laptop-local playback.
- `browser-control`: add or refine resolver-facing endpoints/contract for on-demand programme lookup and metadata extraction used by orchestrator Tier 3.
- `playback`: clarify laptop-local playback success criteria when URL resolution is delivered by updated Tier 2/Tier 3 paths.

## Impact

- Rust orchestrator resolution code in `crates/radiobox-orchestrator/src/resolve.rs` and tier clients (`tier2_api.rs`, `tier3_browser.rs`).
- vm-service API surface in `vm-service/src/index.ts` plus resolver logic in service modules.
- Integration tests covering end-to-end resolve-to-playback path (`crates/radiobox-orchestrator/tests/level4_e2e.rs` and vm-service integration tests).
- Resolver contract hardening for `GET /resolve/on-demand` response fields (`id` vs explicit `vpid`) and error semantics.
- VPN-dependent developer validation flows: UK-routed VM remains required for Tier 2/Tier 3 verification.
