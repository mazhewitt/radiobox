# Four `mcp_contract` tests assert against stale TTS / dispatch behaviour

Status: needs-triage
Reported: 2026-05-13
Reporter: mazda (surfaced by repeated `make test-all` runs on the weather-skill branch)

## What

`cargo test -p radiobox-orchestrator --test mcp_contract` has four
persistently-failing tests:

- `say_live_radio_failure_speaks_both_confirmation_and_error`
  Asserts `body.result.tts_attempts.confirmation.success == true`.
  Confirmation TTS diagnostic isn't being bundled into the failure
  response envelope (or has moved fields).
- `say_post_action_and_typed_error_paths_speak_when_enabled`
  Expects HTTP 404 for an unknown-entity case; orchestrator returns
  500. The error-typing classifier likely moved.
- `say_programme_failure_speaks_error_not_confirmation`
  Asserts a field equals `true`; gets `Null` — diagnostic shape drift.
- `listen_wakeword_no_toolcall_stays_silent_even_when_tts_is_enabled`
  Asserts `result.tts` is `Null` (no TTS attempted on a no-toolcall
  wakeword turn). Actual: TTS *was* attempted (12 ms, success=true,
  voice=en_US-amy-low), so the silent-on-no-toolcall invariant broke.

All four pre-date the [2026-05-13 weather-skill change](../../openspec/changes/2026-05-13-weather-skill/).
Verified by stashing the branch and running `make test-all` against
the unchanged tree — same four failures.

## Why this matters

- **Definition-of-done blocker.** Several recent changes (weather
  skill included) carry "`make test-all` is green" in their DoD.
  As long as these four tests are red, no change can honestly tick
  that box.
- **The asserted invariants are real.** "Silent on no-toolcall
  wakeword" and "concurrent confirmation + resolver TTS" are
  user-visible behaviours. If the tests are right and the code
  drifted, that's a regression in production that's been hidden.
- **Conversely if the tests are stale**, the maintenance debt of
  "always 4 known failures on main" makes new regressions hard to
  spot — every red CI run will look familiar and the bad-faith
  pattern of "just rerun, those always fail" sets in.

## Why I'm not fixing them here

The weather-skill change is scoped to its own §0–§7 task list. Fixing
unrelated test/behaviour drift would muddy the diff and the
investigation needs orchestrator-side digging (probably the
ServerSentEvents / TTS diagnostic shape change). Filing for a
follow-up where the focus is "audit the four failures, decide per-
test whether the assertion or the code is right, fix one side".

## Suggested next step

Pick one test (probably `listen_wakeword_no_toolcall_stays_silent...`
since it's the easiest to read), trace where the TTS dispatch fires
when no toolcall is produced, and decide whether:

1. The orchestrator should not attempt TTS for the
   wakeword + no-toolcall case (test is right; fix the code).
2. The TTS-attempted-but-silent shape is intentional (test is stale;
   update the assertion).

Apply that decision to the test. Then move on to the next failure.
Each is likely a half-hour investigation.

## Acceptance (when promoted)

`make test-all` is green on `main` and a fresh feature branch with
no orchestrator changes.

## Related

- Weather-skill DoD: [openspec/changes/2026-05-13-weather-skill/tasks.md](../../openspec/changes/2026-05-13-weather-skill/tasks.md)
- The 5th historic failure `stop_failure_emits_no_tts_error_span` in
  `tests/span_propagation.rs` shows the same pattern (TTS diagnostic
  shape drift) — group it with these four when investigating.
