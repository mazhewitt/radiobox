## Why

Inside an open yes/no offer window ("you've already heard the latest episode —
want one you haven't?"), a user who answers with a real command instead
("what's the weather") gets SILENCE. The live decider (`gemma4:e4b-nvfp4`)
classes that utterance `unrelated` — pinned as observed model behaviour in
`crates/radiobox-orchestrator/src/skills/bbc_tests.rs`
(`live_decider_gaps_on_this_window_observed_2026_09_12`) — and
`follow_up::classify` treats the `unrelated` verdict as TERMINAL: discard, no
dispatch, no speech. A command the box can normally answer is dropped.

Filed as
`.scratch/follow-up-window-real-command-discarded/01-real-command-inside-yes-no-window-classed-unrelated.md`;
decided 2026-09-21 (Maz): **option 1** — an `unrelated` verdict closes the
window as a dismissal and the utterance falls through to normal routing.

## What Changes

- The decider's `unrelated` verdict is no longer terminal. `classify` maps it
  to the SAME class-2 command arm a `command` verdict takes: the raw utterance
  goes to the picker under the existing open-mic guardrail.
- Nothing else about class 4 changes. A reply the guardrail cannot route
  confidently is still discarded, still never escalated to the aggregator, the
  window still stays open, and the round is still not consumed — so genuine
  cross-talk is protected exactly as before, one layer lower.
- The other discard sources (an answer on an open prompt, an out-of-set
  candidate id, a decider error) are untouched.
- Observability: the receive span carries `follow_up_decider`
  (`answer` / `command` / `unrelated` / `error`) so the false-wake and
  cross-talk analytics can still tell a mislabelled real command from one the
  decider recognised, now that both resolve to the same action.

Accepted risk (recorded with the decision): room cross-talk inside the window
that the picker CAN route may execute as a command. The window's brevity
bounds it.

## Impact

- Affected specs: `continued-conversation`
- Affected code: `crates/radiobox-orchestrator/src/follow_up.rs`,
  `crates/radiobox-orchestrator/src/http/listen/follow_up.rs`
