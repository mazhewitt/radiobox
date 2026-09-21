# A real command spoken inside a yes/no offer window is classed `unrelated` and discarded

Status: done (implemented 2026-09-21) (decided 2026-09-21, Maz: **option 1** — an `unrelated` verdict inside a yes/no offer window closes the window as a dismissal and the utterance falls through to normal routing (picker / regex claims) instead of being discarded)
Reported: 2026-09-12 (inside `openspec/changes/archive/2026-09-12-bbc-episode-navigation`)
Hoisted: 2026-09-13 from `.scratch/archive/bbc-episode-navigation/` at archive time
Reporter: Claude (live decider row, task 4.7 of that change)

## What

When the box has asked a yes/no question ("You've already heard the latest
episode — want one you haven't?") and the user answers with an unrelated real
command instead ("what's the weather"), the live follow-up decider
(`gemma4:e4b-nvfp4`) classes the utterance `unrelated`. The window logic then
**discards** it (window left open) rather than routing it through the picker.
The user gets silence for a command the box can normally answer.

Pinned in `crates/radiobox-orchestrator/src/skills/bbc_tests.rs` (the
`#[ignore]`d live decider test, comment block around the "what's the weather"
row). The sibling gap on that row — "go on then" also classed `unrelated` — is
already closed upstream of the model by the deterministic `AFFIRMATIVES`
pre-check in `follow_up::precheck_in_window`.

## Options

1. Treat `unrelated` as "not an answer" and **fall through to normal routing**
   (picker / regex claims) instead of discarding — the window closes as a
   dismissal and the command runs. Simple; risk is cross-talk from the room
   being executed as a command while the window is open (the reason the
   discard exists).
2. Keep the discard but add a deterministic pre-check: if the utterance matches
   a **known skill claim** (playback verbs, "what's the weather", timer/shopping
   patterns), route it. Narrower; needs the claim list kept in sync.
3. Leave as is and document it — the window is short and the cost is one
   repeated command.

## Where it lives

- `crates/radiobox-orchestrator/src/follow_up.rs` — `precheck_in_window`, the
  window decision
- `crates/radiobox-orchestrator/src/skills/bbc_tests.rs` — the pinned live row


## Comments

- 2026-09-21 (Maz, via scratch-loop): decided option 1 (fall through). Accepted risk: room cross-talk inside the short window may execute as a command; the window's brevity bounds it. Any spec scenario that says the utterance is discarded needs a delta in the same change.
- 2026-09-21 (Claude, implementer): DONE. `follow_up::classify` now maps
  `FollowUpDecision::Unrelated` to `FollowUpAction::RunCommand { utterance }`
  (`crates/radiobox-orchestrator/src/follow_up.rs`), so the reply falls through
  to the EXISTING class-2 command arm — picker + `decide_command_arm` — rather
  than being discarded. Cross-talk protection is unchanged in outcome, just one
  layer lower: an utterance the guardrail cannot route is still discarded, the
  window still stays open, the round is still not consumed, and the aggregator
  is still unreachable (`route_picker_only` has no aggregator phase). The other
  `Discard` sources (answer-on-open-prompt, out-of-set candidate id, decider
  error) are untouched. No extra LLM call for the decider; phase 1 of
  `route_picker_only` is regex claims, so a claimable command costs nothing
  more. Observability: the receive span now carries `follow_up_decider`
  (`answer` / `command` / `unrelated` / `error`) alongside `follow_up_action`,
  so analytics can still separate "decider said unrelated → routed" from
  "decider said command". Spec delta:
  `openspec/changes/follow-up-unrelated-falls-through/` (validates --strict).
  Tests: new unit
  `classify_unrelated_falls_through_to_the_command_arm_with_the_raw_utterance`
  and new integration
  `an_unrelated_verdict_on_a_real_command_runs_it_and_closes_the_window`
  (`tests/http_listen_follow_up.rs`); flipped
  `classify_non_dismissal_reply_still_reaches_the_decider_path`,
  `affirmative_is_not_an_answer_on_a_multi_candidate_window`,
  `classify_guards_a_stray_ordinal_against_the_candidate_count` and bbc_tests'
  `cross_talk_row_is_discarded_by_the_command_arm_and_leaves_the_window_open`.
  RED confirmed before the fix; reverting the one-line mapping turns 4 unit
  tests + the integration test red again. The `#[ignore]`d live-decider row
  still pins the model gap ("what's the weather" → `unrelated`) but its comment
  now records that the verdict is no longer terminal.
- 2026-09-21 (scratch-loop, post-critic): three additions before landing.
  (1) A pre-check hit whose guard fails (`Accept` on a multi-candidate window,
  out-of-range `Ordinal`) now returns `Discard` explicitly — the decider never
  ran there, so the placeholder `Unrelated` must not be read as a verdict and
  routed. (2) The cross-talk guarantee is now proven through a REAL configured
  picker, not a hand-fed `decide_command_arm(false,false)`: two `/listen`
  integration tests (`cross_talk_the_picker_cannot_route_is_discarded_through_
  the_real_guardrail`, `..._sends_to_the_aggregator_is_discarded`) drive
  decider→`unrelated` then picker→invalid token / aggregator id, and assert
  discarded + window open + zero `/play` + the picker consulted exactly once.
  Mutation: reverting the fall-through makes both RED on the picker-count
  assertion. (3) Doc comment corrected — the window closes only if routing
  runs something; otherwise it stays open. Sized risk, per the critic: every
  phase-1 regex claim is an anchored full-phrase pattern, so room speech has
  to be a verbatim command to be claimed without the picker.

