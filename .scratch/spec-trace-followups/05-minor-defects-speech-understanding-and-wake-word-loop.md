# Two minor defects: unresolved-entity error omits what was heard; missing boop asset is not logged

Status: done (implemented 2026-11-22) — was: ready-for-agent (unit 1 landed 2026-11-22; remaining: unit 2 — missing boop asset WARN) — was: ready-for-agent (2026-11-22 — two independent units, each specified, offline-verifiable; do one per iteration)
Priority: low (neither changes what a listener hears)
Reported: 2026-11-22
Reporter: claude (spec-trace run 1, `.scratch/spec-traceability/runs/run1-core-voice/`)

Both specs are already right. Do not edit `openspec/specs/` from this ticket.

## Unit 1 — the unresolved-entity error does not include `heard_text`

Scenario: `speech-understanding/tool-identified-but-entity-cannot-be-resolved`
("the error names the unresolved station and includes the `heard_text`").

- **Now:** `play Station Xyzzy` fails with a message naming the kind, the name
  and the tool, but not what was heard. `VoiceError::UnresolvedEntity`
  (`crates/radiobox-voice/src/types.rs:272`) carries no `heard_text`, and
  `map_voice_error` (`crates/radiobox-orchestrator/src/http/errors.rs:373`)
  passes its message through.
- **Intent:** the original change asked for it
  (`openspec/changes/archive/2026-04-18-radiobox-voice-gemma4/tasks.md`, task
  5.3) so a developer can see what the model heard. `heard_text` is in scope
  where the error is raised. Nothing later decided against it.
- **Build:** carry `heard_text` on the error and include it in the message.
  The spoken apology ("Sorry, I could not find that BBC audio.") and the HTTP
  status and `error.kind` do not change.
- **Test surface:** `crates/radiobox-voice` resolve tests for the error text;
  `crates/radiobox-orchestrator/tests/mcp_contract_say.rs` already pins the 404
  `unknown_entity` case and can assert the message.

## Unit 2 — a missing boop asset is never logged at the no-speech bail

Scenario: `wake-word-loop/missing-boop-asset-degrades-gracefully` ("the service
logs a WARN indicating the missing boop asset").

- **Now:** with the `boop` id absent from the canned manifest, a first-window
  no-speech bail in `alsa` mode goes `turn_policy` GIVE_UP
  (`satellite/src/turn_policy.py:165`) → `post_listening_cancel`
  (`satellite/src/wake_turn.py:327`) and logs nothing.
  `late_boop_available()` (`satellite/src/canned.py:226`) is a silent lookup,
  and the "boop cue missing" WARN lives in `play_late_boop`, which this path no
  longer calls (the gate was added in `bc0eb37e`).
- **Effect:** the behaviour is right (cancel, no second window, back to
  listening). But an operator sees a box that never boops after a bare wake
  word, with nothing in the logs to say why.
- **Build:** log the WARN on this path, once per process as `play_late_boop`
  does (do not log it on every bail).
- **Test surface:** `satellite/tests/` for `turn_policy` / `wake_turn`, using
  `caplog`. If you add a new `satellite/src/*.py` module, add it to
  `py-modules` in `pyproject.toml` or the container install omits it.

## For both units

Failing test first; mutation-test it. When done, tag the test with the
scenario ID and record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`
(`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).

## Comments

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — Unit 1 landed

Unit 1 is done: the unresolved-entity error now includes `heard_text`. I added `heard_text: String` to `VoiceError::UnresolvedEntity`, and the message now ends with "(heard: '<heard_text>')". `resolve()` fills the field from the parsed command. The 404 status, `error.kind` `unknown_entity`, the tool name and the spoken apology ("Sorry, I could not find that BBC audio.") are unchanged; `map_voice_error` already builds the message from the error text. Five test-only constructors in the orchestrator needed the new field (empty string) to compile.

TDD order: extended `resolve_unresolved_station_error_is_byte_identical` (new expected string and field) and added an assertion to `say_post_action_and_typed_error_paths_speak_when_enabled` that the 404 message contains "Station Xyzzy" and "play station xyzzy". The /say test went red first, then both passed.

Mutation check: with `{heard_text}` removed from the message, both tests failed; code restored.

Traceability: both tests tagged `spec: speech-understanding/tool-identified-but-entity-cannot-be-resolved`; `spec_trace.py apply`, `promote --method mutation --by opus`, `scan --update-baseline` dropped the scenario from `baseline.txt`. Scan gate clean.

Gate: `make test-local` exit 0. `make test-all` not run. Unit 2 (missing-boop WARN) not started.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — Unit 2 landed

Ticket 05 unit 2 is done. When the boop asset is missing, the first-window no-speech bail in alsa mode now logs a WARN about it, once per process. The bail still cancels the listen window, opens no second window and returns to listening, as before.

Changes:
- `satellite/src/canned.py`: the once-per-id missing-cue WARN that `play_cue` already had is now a small helper, `warn_cue_missing_once(phrase_id)`. `play_cue` calls it, so its own behaviour is unchanged.
- `satellite/src/wake_turn.py`: the first-window `ActionKind.GIVE_UP` branch calls `canned.warn_cue_missing_once("boop")` before posting the cancel. The policy only returns GIVE_UP after the first window when boop is unavailable. The second-window give-up goes through `windows._run_second_window`, so it is not affected.

Test: `test_first_window_bail_with_boop_missing_warns_once_per_process` in `satellite/tests/test_wakeword_cancel.py`.
- It runs `run_loop` twice with an empty `_CANNED_BY_ID`. The real gate runs, and neither `late_boop_available` nor `play_late_boop` is stubbed.
- It checks the real `radiobox.wakeword` logger with caplog, and asserts exactly one boop WARN, two cancel POSTs and no dispatch.
- It was red before the change.
- Mutation test: removing the WARN call made it red, and turning off the once-only check made it red. Both files were restored byte-for-byte and the test went green again.

Traceability: the scenario is tagged and in the ledger, applied and promoted to `verified` by mutation. `scan --update-baseline` removed it from `baseline.txt`.

Gate: `make test-local` exit 0. Nothing deferred.
