# Four `mcp_contract` tests assert against stale TTS / dispatch behaviour

Status: resolved
Reported: 2026-05-13
Resolved: 2026-05-14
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

## Resolution (2026-05-14)

All four failures (plus two more pre-existing failures in
`tests/span_propagation.rs` that surfaced during the same audit) were
real regressions, not stale tests. The tests asserted the correct
invariants; production code had drifted. Five distinct fixes:

1. **`listen_wakeword_no_toolcall_stays_silent...`** — `suppress_wakeword_no_toolcall_error_for_source`
   in [http.rs](../../crates/radiobox-orchestrator/src/http.rs) matched
   on the string `"no tool call"`, but the actual `VoiceError::NoToolCall`
   message is `"model did not pick any tool — ..."`. The phrase had
   drifted in `radiobox-voice/src/types.rs` without updating the
   suppression check. Net effect: wakeword users were hearing error TTS
   on every gemma prose-refusal, contradicting
   [`project_voice_audio_refusal`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_voice_audio_refusal.md).
   Fix: update suppression phrase to `"did not pick any tool"`.

2. **`say_post_action_and_typed_error_paths_speak_when_enabled`** —
   `radiobox_voice::resolve::resolve` returns a typed
   `VoiceError::UnresolvedEntity` for unknown station names, but both
   `BbcSkill::dispatch` and `LlmFallthroughSkill::try_dispatch` were
   blanket-mapping resolve errors to `SkillFailureKind::Internal` (→
   HTTP 500), dropping the typed `tool` field too. Test expected 404
   `unknown_entity`. Fix: typed mapping for `UnresolvedEntity` →
   `UnknownEntity` carrying the tool name. Added in both
   [bbc.rs](../../crates/radiobox-orchestrator/src/skills/bbc.rs) and
   [llm_fallthrough.rs](../../crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs).

3. **`say_programme_failure_speaks_error_not_confirmation`** —
   `dispatch_audio` Err branch spoke the error TTS but discarded the
   diagnostic (`let _ = speak_error(...)`), so the failure response
   envelope had no `result.tts` field. Fix: extend `SkillFailure` with
   `existing_error_tts: Option<Value>`; capture and propagate.

4. **`say_live_radio_failure_speaks_both_confirmation_and_error`** —
   `dispatch_live_station` runs confirmation TTS in a `tokio::join!`
   with the play call, but the `?` on a play failure dropped the
   confirmation diagnostic. Fix: extend `SkillFailure` with
   `confirmation_tts: Option<Value>`; capture and propagate.

5. **`stop_failure_emits_no_tts_error_span`** (the 5th flagged below)
   and **`inbound_turn_id_forwarded_to_resolver_and_spans_share_it`**
   (newly surfaced) — stop failure was speaking an error ("Sorry, I
   could not control playback") which is jarring for a "user wants to
   be done" command. And the `voice.intent` span was no longer being
   emitted because the orchestrator runtime bypasses
   `radiobox_voice::intent()` and calls `ollama::chat` directly via
   `LlmFallthroughSkill`. Fixes: silence the stop-failure error TTS;
   add a `voice.intent` `SpanGuard` around `resolve_via_llm`.

The two added fields on `SkillFailure` (`confirmation_tts` and
`existing_error_tts`) carry serialized `TtsDiagnostic` as `Value` to
avoid leaking the orchestrator's `tts.rs` types into `radiobox-voice`.
They round-trip back via a new
`take_skill_failure_tts_diagnostics` helper at the post-listen /
post-say boundary.

`make test-all` (= `./deploy/test-all.sh local`) is green on `main`.

## Related

- Weather-skill DoD: [openspec/changes/2026-05-13-weather-skill/tasks.md](../../openspec/changes/2026-05-13-weather-skill/tasks.md)
- The 5th historic failure `stop_failure_emits_no_tts_error_span` in
  `tests/span_propagation.rs` — same pattern as #4 above; fixed in the
  same pass.
