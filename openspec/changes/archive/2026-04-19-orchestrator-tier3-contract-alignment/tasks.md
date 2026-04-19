## 1. Baseline VM-Service Integration Stability (vm)

- [x] 1.1 Get the vm-service integration suite fully green and document the passing command/output as the baseline gate before orchestrator contract work starts.

## 2. Tier 3 Client Contract Alignment (mac-studio)

- [x] 2.1 Update `crates/radiobox-orchestrator/src/tier3_browser.rs` to call vm-service `POST /playback/play` after Tier 3 navigation instead of posting hardcoded `Play` locator payloads to `/action`.
- [x] 2.2 Parse the vm-service playback response into explicit success/error handling so Tier 3 failures include returned playback-state context.

## 3. Test and Fixture Updates (mac-studio)

- [x] 3.1 Update orchestrator Tier 3 unit/integration tests to assert `/playback/play` contract usage and remove expectations tied to button-label clicking.
- [x] 3.2 Add or update failure-path tests to verify propagated vm-service control-state diagnostics when playback cannot be started.

## 4. Verification and Regression Checks (mac-studio)

- [x] 4.1 Run the relevant orchestrator test suite (including Tier 3 coverage) and confirm no regressions in Tier 2 fallback behavior.
- [x] 4.2 Manually smoke the Tier 3 fallback path against the VM service contract and record outcomes in change notes before merge.

## Validation Notes

- vm-service baseline gate (Task 1.1): `cd vm-service && VM_SERVICE_URL=http://192.168.1.87:3000 npm run test:integration` -> `11 passed, 0 failed`.
- Orchestrator Tier 3 contract coverage: `VM_SERVICE_URL=http://192.168.1.87:3000 cargo test -p radiobox-orchestrator tier3_navigate_and_play_radio4 -- --nocapture` -> pass.
- Tier 2 fallback + diagnostics coverage: `cargo test -p radiobox-orchestrator cli_play_radio_ -- --nocapture` -> pass (includes fallback success and playback-state error diagnostics tests).
- Manual Tier 3 smoke: `VM_SERVICE_URL=http://192.168.1.87:3000 cargo run -p radiobox-orchestrator -- play radio4` -> success (`Resolved via Tier 3 (Browser) ...`, `Playback started in browser`).
