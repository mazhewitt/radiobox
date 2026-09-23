# No-route teaching backstop: off-menu requests point at help instead of sounding like ASR failure

Status: done (implemented 2026-09-22; live Pi listen check outstanding: say an off-menu request after a confident wake and hear the teaching line)
Reported: 2026-07-22
Reporter: mazda (from the voice-help explore session)

Today an off-menu request ("hey jarvis, order a pizza") lands in the
no-route path and gets **"Sorry, I didn't get that."**
(`crates/radiobox-orchestrator/src/http/listen/mod.rs:637`) — which sounds
like the assistant misheard, so the user repeats themselves louder. With
the help skill in place, a confident-wake no-route can become a teaching
moment: "I can't do that — I can play radio and podcasts, set timers, and
a few other things. Ask me what I can do."

Context: the aggregator prompt deliberately dropped prose refusals in slice
S3 (`skill_prompts.rs:24-27`) because they failed silently — so the
*handler*, not the LLM, is the right place for capability-aware refusal
wording. This issue changes only the no-route response string selection.

## Design sketch

- In the no-route branch, replace the generic apology with a short
  capability-pointer message (reuse/derive from 02's authored top-level
  overview — one source of truth, don't fork the wording).
- **Preserve all existing gating**: `suppress_wakeword_no_toolcall_error`
  and `no_route_wake_confidence` behaviour must be unchanged — a false
  wake must stay silent, not deliver a capabilities pitch to an empty
  room. Only the *confident-wake, real-utterance* case changes wording.
- Consider two variants: utterance transcribed but unroutable → teaching
  message; ASR produced nothing usable → keep the current "didn't get
  that" (it genuinely didn't hear). Don't conflate the two failure modes.

## Gates to land

- **G4**: 02 landed; wording sourced from 02's overview content.
- Tests cover: confident wake + off-menu utterance → teaching message;
  low-confidence wake → silence (unchanged); ASR-empty → unchanged
  apology.
- Log/observability: keep the no-route reason distinguishable in logs so
  false-wake analytics (`analyse-logs` wake-confidence work) aren't
  polluted by the wording change.
- `make test-all` green.


## Comments

- 2026-09-21 (Maz, via scratch-loop): go for promotion. The loop's iteration = proposal + spec delta + tasks, then task group 1.
- 2026-09-22 (implementer): promoted to `openspec/changes/no-route-teaching-backstop/` (validated `--strict`) and implemented.
  Wording: **"I can't do that. I can do radio and podcasts, music, timers, weather, shopping list, maths and lights. Ask me what I can do."** (24 words), composed at runtime from the new `radiobox_common::help_topics::CATEGORIES` — the shared category spine the authored `OVERVIEW` also names; a doc-shape test fails if the teaching line names a category `OVERVIEW` does not.
  Gating untouched: `suppress_wakeword_no_toolcall_error`, `no_route_wake_confidence` and `src/http/listen/suppress_no_route_tests.rs` are byte-identical; a low-confidence wake still speaks nothing (test asserts Piper is never called). The "ASR heard nothing" mode is structurally separate — the `stripped_empty` wake-only short-circuit (`http/listen/mod.rs` ~line 138) returns its own late-boop shape long before the no-route `Err(..)` arm, so it was not touched and did not need a variant.
  Observability gate: new `orch.recv` span attr `no_route_response` = `teaching` | `silent` (`outcome=no_speech` and `route_path` unchanged), so wake-confidence analytics keep the spoken/suppressed split without keying off the phrase.
  Tests: `listen_confident_no_route_speaks_the_teaching_line`, `listen_confident_no_route_span_marks_the_teaching_response`, `listen_low_confidence_no_route_span_marks_silent`, `listen_non_wakeword_source_no_route_speaks_the_teaching_line` (all RED first), plus `listen_wakeword_no_toolcall_missing_confidence_speaks_the_teaching_line` flipped; `cargo test -p radiobox-orchestrator` green. Piper length risk checked: prod `tts_timeout_secs: 30` and the ~60-word help overview already speaks on this path.
  The `make test-all` gate above is the dispatch loop's, not this change's; `make test-local` was run here.
- 2026-09-22 (scratch-loop, post-critic): wording changed from "I can do radio
  and podcasts, …" to "I can help with radio and podcasts, music, timers,
  weather, the shopping list, maths and the lights" (27 words, budget now 30);
  `no_route_response` gained a third value `skill_voiced` for the case a lower
  layer already spoke; the voice-help delta is MODIFIED not ADDED (the archive
  CLI throws on an ADDED collision). `make test-local` EXIT=0 after the fixes.
  Whether the line SOUNDS right is the live Pi check still owed.

