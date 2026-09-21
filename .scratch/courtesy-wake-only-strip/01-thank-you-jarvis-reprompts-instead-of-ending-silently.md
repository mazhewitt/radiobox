# "thank you, jarvis." on the wakeword source re-prompts instead of ending as a courtesy turn

Status: done (implemented 2026-09-21, deployed to the Pi 2026-09-21) — was: ready-for-agent — decided 2026-09-21 (Maz): run the courtesy check BEFORE the wake-only strip's reprompt decision. In `crates/radiobox-orchestrator/src/http/listen/mod.rs` (~302-330, `strip_wakeword` → `StrippedEmpty` → late-boop/reprompt), when the strip yields `StrippedEmpty` AND `courtesy::is_courtesy_phrase(<the ORIGINAL transcript with the wake name removed>)` is true, end the turn as the silent `courtesy` outcome (same `SkillOutcome`/span stamping as `skills/courtesy.rs`, `outcome=courtesy` on `orch.recv`, no follow-up window, NO reprompt boop). A genuine wake-only utterance ("hey jarvis.", "jarvis") keeps today's reprompt path byte-identical. Test surface: `crates/radiobox-orchestrator/tests/courtesy_turn.rs` (add the wakeword-source "Thank you, jarvis." case: Piper never called, no `expecting_reprompt`, span stamped) + `wake_phrase.rs` tests (the `thank you, jarvis.` → `StrippedEmpty` assertion stays; the new behaviour lives in listen, not in the strip). Spec: `speech-understanding` "Courtesy phrases are terminal non-command turns" (archived 2026-09-20) already covers the outcome; the wake-phrase-only scenario at ~563 names "thank you, jarvis." as an observed wake-only mis-transcription — add a scenario via an OpenSpec change dir stating the courtesy check takes precedence.
Reported: 2026-09-21
Reporter: Claude (residual from `archive/courtesy-phrase-turns/01`, surfaced by the implementer)

## What

`wake_phrase::strip_wake_only_utterance` (`wake_phrase.rs:315-338`) treats a short
utterance ending in a j-word as Whisper's rendering of the bare wake phrase and
names "thank you, jarvis." explicitly as an observed prod case. That fires
BEFORE the claim phase, so the 2026-09-20 courtesy pre-claim never sees it: the
user says "thank you, jarvis" and gets the late boop + a second listen window,
where "thank you" alone now ends silently.

## Decision (recorded)

Courtesy wins over the reprompt for that exact phrase set; everything else that
strips to empty still re-prompts. Rationale: a wake-only "hey jarvis" is a user
waiting for a prompt; "thank you, jarvis" is a sign-off, and a boop after a
sign-off is the annoyance the courtesy change set out to remove.

## Comments

- 2026-09-21 (scratch-loop, opus-implementer + critic): **done.** New guarded
  arm in `http/listen/mod.rs`: `StrippedEmpty` on the wakeword source with
  `is_courtesy_phrase(raw_transcript)` true continues the pipeline with the raw
  transcript, so `CourtesySkill` pre-claims it (silent, `outcome=courtesy`, no
  boop, no `expecting_reprompt`); logs `wake.stripped_empty_courtesy`. Wake-only
  path byte-identical (`http_listen_follow_up::wake_phrase_only_transcript_reprompts_and_holds_the_listen_window`
  still green). Test: `tests/courtesy_turn.rs::courtesy_addressed_to_the_wake_name_beats_the_wake_only_reprompt`
  (RED on HEAD, mutation-checked). Spec delta `openspec/changes/courtesy-beats-wake-only-strip/`
  (two MODIFIED requirements; archive owed). Known gap recorded in its
  proposal: a mis-heard NAME ("thank you, java.") still re-prompts. `make test-local` EXIT=0.
