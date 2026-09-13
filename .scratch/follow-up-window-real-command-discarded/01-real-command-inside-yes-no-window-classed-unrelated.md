# A real command spoken inside a yes/no offer window is classed `unrelated` and discarded

Status: ready-for-human — a routing-policy decision (see "Options"), not a bug an agent can pick a side on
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
