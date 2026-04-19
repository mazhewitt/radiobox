## Why

Phase 2 established a state-aware playback contract in the VM browser service, but the Rust Tier 3 client still hardcodes a raw `Play` button click via `/action`. This keeps button-label trivia in the orchestrator and creates brittle failures when page state differs, so aligning the client now reduces false negatives before broader Tier 3 hardening.

## What Changes

- Replace the Tier 3 live-radio play flow in the Rust orchestrator to call the vm-service `/playback/play` endpoint instead of posting a hardcoded a11y locator to `/action`.
- Map vm-service playback responses into orchestrator-side success and error handling so failures include actionable control-state context.
- Update Tier 3 tests and fixtures to validate contract usage and expected handling paths.
- Remove the now-obsolete hardcoded `{"role":"button","name":"Play"}` assumption from orchestrator Tier 3 logic.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `live-radio`: Tier 3 browser fallback requirements are updated so playback initiation uses the vm-service playback contract rather than a fixed button-label action call.

## Impact

- Rust code in `crates/radiobox-orchestrator/src/tier3_browser.rs` and related Tier 3 integration tests.
- Cross-service contract usage between orchestrator and vm-service (`/playback/play` response handling).
- No new deployment target; change applies to the existing Mac Studio orchestrator and Linux VM service path in Phase 2.
