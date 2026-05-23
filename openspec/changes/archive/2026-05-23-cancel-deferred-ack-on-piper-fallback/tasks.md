## 1. Satellite endpoint (satellite, Python)

- [x] 1.1 Write a failing unit test for the aiohttp `POST /cancel-ack` route in `satellite/tests/` that asserts 202 + `cancel_pending_ack` invocation with reason `orchestrator_speech` when a timer is armed.
- [x] 1.2 Write a failing unit test for the no-armed-timer case asserting 202 + no error log + no side effects.
- [x] 1.3 Add the `POST /cancel-ack` route handler to the loopback HTTP server in `satellite/src/wakeword.py` (alongside the existing `/play-canned/<id>` handler). Reuse `cancel_pending_ack("orchestrator_speech")`. Return 202 unconditionally with an empty body.
- [x] 1.4 Confirm the new route inherits the existing loopback-only binding (no new bind config needed). Add a test that verifies the route is registered on the same app instance as `/play-canned/<id>`.
- [x] 1.5 Add the INFO log `ack.cancelled_by_orchestrator_speech` inside `cancel_pending_ack` (or at the route handler) for the armed-timer cancel branch. Verify by log assertion in test 1.1.

## 2. Orchestrator satellite client method (orchestrator, Rust)

- [x] 2.1 Write a failing unit test in `crates/radiobox-orchestrator/src/satellite_client.rs::tests` that spins up a mock satellite returning 202 on `POST /cancel-ack` and asserts `client.cancel_ack().await.is_ok()`.
- [x] 2.2 Write a failing unit test for the transport-error case asserting the method returns `Err(SatelliteError::...)` (so callers can log) without panicking.
- [x] 2.3 Implement `pub async fn cancel_ack(&self) -> Result<(), SatelliteError>` on `SatelliteClient`, modelled on `play_canned` but with an empty body and treating any 2xx as success.

## 3. Orchestrator call sites (orchestrator, Rust)

- [x] 3.1 Write a failing test in `crates/radiobox-orchestrator/src/confirmation.rs::tests` that uses the existing mock-satellite/mock-Piper harness to assert: when `dispatch_confirmation` is called with text that has no canned mapping, the mock satellite records a `POST /cancel-ack` call **before** the Piper `/speak` call lands.
- [x] 3.2 Write a failing test asserting the cancel call is NOT issued on the successful canned short-circuit path (when `/play-canned/<id>` returns 202).
- [x] 3.3 Write a failing test asserting the cancel call IS issued from `speak_error` for error prose.
- [x] 3.4 Write a failing test asserting a cancel transport failure logs `ack.cancel_failed` at WARN and does NOT affect the Piper-call outcome (TTS diagnostic reflects only the Piper attempt).
- [x] 3.5 Modify `speak_for_voice` (or add a small wrapper called from both `dispatch_confirmation`'s fallback branch and `speak_error`) so that the cancel-ack call is issued before invoking `tts_client.speak()`. Use `tokio::spawn` to keep it fire-and-forget; log WARN on failure inside the spawned task.
- [x] 3.6 Verify the cancel is NOT issued on the canned-success branch (i.e. only on the path that actually reaches `speak_for_voice`).

## 4. Deployment plumbing

- [x] 4.1 Bump the satellite (wakeword) container image tag in `deploy/ansible/inventory/group_vars/laptop_vms.yml` (→ `v1.0.0-20260523b`). Note: only `laptop_vms.yml` pins `wakeword_image_tag`; the Pi inventory (`pi.yml`) inherits the rev-based default from `all.yml`, so no separate bump is needed there.
- [x] 4.2 Verify `make deploy-utm` rebuilds and ships the new image. No new env vars to add.

## 5. UTM smoke tests (manual, satellite + orchestrator)

- [x] 5.1 UTM smoke: ask "when is the next Mr Green day?" and confirm only the Piper-rendered prose plays (no overlapping `aye_alright` / `right_you_are` / `will_do`). Check satellite logs for `ack.cancelled_by_orchestrator_speech`.
- [x] 5.2 UTM smoke: ask "what's the weather like today?" — same expectation, same log check.
- [x] 5.3 UTM smoke: ask "play radio 4" — the canned path is unchanged; confirm `playing_radio_4` plays without `ack.cancelled_by_orchestrator_speech` in logs (canned path does NOT issue the cancel).
- [x] 5.4 UTM smoke: trigger an error prose path (e.g. ask something the orchestrator rejects) and confirm only the error prose plays — no ack collision.
- [x] 5.5 UTM smoke: ask a slow LLM-aggregator question (e.g. "play the in our time about beethoven"). Confirm the ack still fires during the search delay (the cancel is issued only when `speak_for_voice` is about to run, which on the aggregator path may also Piper-render — verify the observed behaviour matches the design and update the design or the implementation if not).

## 6. Spec sync + archive readiness

- [x] 6.1 Run `openspec validate cancel-deferred-ack-on-piper-fallback --strict --type change` — passes.
- [x] 6.2 After UTM smoke passes, run `/opsx:verify` to confirm implementation matches the change artifacts.
- [ ] 6.3 Sync delta specs to `openspec/specs/wake-word-loop/spec.md` and `openspec/specs/spoken-response/spec.md` via `/opsx:sync` (or as part of `/opsx:archive`).
