## 1. Config

- [x] 1.1 Add `no_route_wake_confidence: f32` to `Config` in `crates/radiobox-orchestrator/src/config.rs`, parsed from `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`, default `0.80`; log the resolved value at startup like the sibling rank thresholds.
- [x] 1.2 Add `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` to the orchestrator `group_vars` / `.env.j2` for Pi + UTM (env-only → re-render + `systemctl restart`, no from-scratch deploy).

## 2. Suppression predicate (TDD)

- [x] 2.1 Write a failing unit test in `http/listen.rs` covering the `source × wake_confidence × threshold → speak?` table: confident wakeword miss → speak; below-threshold wakeword miss → silent; missing confidence → speak (fail-open); non-wakeword → speak; threshold boundary (`==` speaks, `<` suppresses).
- [x] 2.2 Replace `suppress_wakeword_no_toolcall_error_for_source(source, failure)` with `suppress_wakeword_no_toolcall_error(source, failure, wake_confidence, threshold)` implementing: `source == "wakeword" && message.contains("did not pick any tool") && wake_confidence.is_some_and(|c| c < threshold)`.
- [x] 2.3 Thread `wake_confidence_f32` and `state.config.no_route_wake_confidence` into the `Err(failure)` arm's `should_speak` computation in `post_listen`. Confirm tests from 2.1 pass.

## 3. Spoken feedback wiring

- [x] 3.1 Confirm the no-tool failure flows through `finalize_listen_error` → `speak_error()` Piper path with the apology phrase "Sorry, I didn't get that." (reuse existing path; no new canned asset). Adjust phrase source if needed so the wakeword no-route case renders this wording.
- [x] 3.2 Verify the listen-window duck is released on the now-spoken path (parity with the existing silent path).

## 4. Verification

- [x] 4.1 `make test-local` green.
- [x] 4.2 `make test-all` (UTM): all probes + ZW6 fixture wakeword→/listen round-trip + play round-trip pass. The full-run wakeword-stop leg tripped a pre-existing systemd "Start request repeated too quickly" rate-limit (container SIGKILL/137) from back-to-back restart-heavy fixtures; re-running that leg in isolation passes (`wakeword-stop-fixture-e2e.sh` → ✓). Not caused by this change (orchestrator-only).
- [ ] 4.3 Manual spot-check on UTM/Pi: a confident in-scope-but-unroutable utterance speaks the apology; a quiet/accidental wake stays silent. (User hardware check — automated equivalents added in `http_listen.rs`: confident-speaks + low-confidence-silent assert against a Piper stub.)
- [x] 4.4 Note in the change/PR: `0.80` is an unvalidated default — schedule a retune from fresh `wake_confidence`-bearing activation captures after deploy. (Captured in proposal.md, design.md Risks, and the `orchestrator.env.j2` comment, which also notes the effective silent band is [RADIOBOX_WAKE_CONFIDENCE, this value).)
