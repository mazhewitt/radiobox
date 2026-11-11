# Multi-timer intent surface: schemas, prompts, regexes, disambiguation

Status: ready-for-human — **no longer waits for 02** (2026-11-11, Maz); 03 is DONE; still lands after 04, and its acceptance gate can now use the `test-all` corpus-replay leg on the Studio (`corpus-replay-per-quant-ci-gating`, refined 2026-11-11) — was: ready-for-human (re-triaged 2026-07-21) — hard-blocked on 03 and 04 (neither implemented), and the acceptance gate needs per-quant corpus replay against the prod gemma nvfp4 on the Mac Studio; nvfp4 prompt-drift risk means a human reviews replay results
Reported: 2026-07-07
Reporter: mazda (from the timer-stack review session)

Part 3 of 3 of multi-timer. Depends on 03 (service selectors exist) and
04 (fire pipeline announces labels). **Riskiest layer — land last, gate
through the corpus-replay tests.**

Cross-filed from voice-help (2026-07-22 spike + 2026-07-26 change): the
prod extractor today parses 'set another timer for five minutes' / 'set
another five minute timer' / 'set one more timer for five minutes' as
**extend_timer**, and 'set a/start a second timer for five minutes' as
no-tool-call — add these to this issue's corpus. Until this lands, the
help docs only teach 'set a NEW timer …' (enforced by
`help_topics::doc_shape_tests::timer_docs_do_not_teach_forbidden_multi_timer_phrasings`);
when this issue ships label/selector phrasings, update
`radiobox_common::help_topics::TIMERS` (multiple subtopic) and that test
together.

## Surfaces that change (all four must stay in sync)

1. **Tool arg structs** (`crates/radiobox-common/src/tool_schemas.rs:86-116`):
   `StartTimerArgs` gains `label: Option<String>`; `CancelTimerArgs` /
   `PauseTimerArgs` / `ResumeTimerArgs` / `ExtendTimerArgs` /
   `QueryTimerArgs` gain a selector (`label: Option<String>`). All
   `#[serde(default)]` so old-shape tool calls keep deserialising.
2. **Tool JSON schemas + aggregator fragment**
   (`crates/radiobox-common/src/skill_prompts.rs:275-311` —
   `TIMER_PROMPT_FRAGMENT`, `timer_tools()` / per-tool schemas).
3. **Scoped skill prompt** (`TIMER_SCOPED_SYSTEM_PROMPT`,
   `crates/radiobox-orchestrator/src/skills/timer.rs:35-64`).
   ⚠ This is a near-verbatim duplicate of `TIMER_PROMPT_FRAGMENT`'s
   per-tool guidance + few-shots — collapse the duplication while editing
   (derive the scoped prompt from the shared fragment; only the
   cross-skill rules legitimately differ), otherwise every multi-timer
   prompt tweak must be made twice and *will* drift.
4. **Regex fast path** (`TIMER_PATTERNS`, `skills/timer.rs:71-124`):
   label capture for "set a pasta timer for 10 minutes" /
   "cancel the pasta timer"; unlabelled phrasings keep matching with no
   selector (backward compatible).

## Disambiguation

"Cancel the timer" with two running → the service returns
`Ambiguous { candidates }` (issue 03) → the skill returns a
`follow_up` outcome ("You have a pasta timer and an egg timer — which
one?"). The **follow-up window infrastructure already exists** on
`SkillOutcome` (`follow_up`, one-hop cap, satellite re-arm) — no new
machinery, just a timer clarification handler.

## Risk: nvfp4 extraction fragility

Known landmines from prior work (see memory/corpus history):
- gemma nvfp4 + `think:false` hallucinates on scoped extraction — the
  verbatim-copy prompt rule must extend to labels ("use the user's word
  for the label, verbatim — never invent one")
- adding parameters to tool schemas has previously shifted tool-selection
  behaviour on quantised models

Gate: extend `crates/radiobox-voice/tests/corpus_replay*` and the routing
matrix with labelled/multi-timer utterances **before** prompt changes,
and run the per-quant replay to catch regressions on the existing
single-timer corpus. `make test-all` before done, per CLAUDE.md.

## Spec deltas on promotion

`openspec/specs/voice-timers/spec.md`: single-timer requirement,
set-replaces scenario, cancel/pause/resume/extend/query requirements all
need label-aware deltas; new disambiguation requirement + scenarios.

## Suggested utterance set (for few-shots + corpus)

- "set a pasta timer for 10 minutes" → start_timer(600, label="pasta")
- "set another timer for 5 minutes" → start_timer(300) (unlabelled add)
- "cancel the pasta timer" → cancel_timer(label="pasta")
- "cancel the timer" (2 running) → clarify follow-up
- "how long left on the egg timer" → query_timer(label="egg")
- "how are my timers doing" → query_timer() → summary of all
