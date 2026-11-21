# Two minor defects: unresolved-entity error omits what was heard; missing boop asset is not logged

Status: ready-for-agent (2026-11-22 — two independent units, each specified, offline-verifiable; do one per iteration)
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
