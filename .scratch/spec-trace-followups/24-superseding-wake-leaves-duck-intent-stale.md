# A wake that supersedes an open follow-up window leaves the playback intent stuck at "ducked"

Status: done (implemented 2026-11-24) — was: ready-for-agent (2026-11-23 — one cause, orchestrator-only, offline-verifiable; a failing test already exists in outline, see Test surface)
Priority: low (minor out-trade: nothing audible today; internal state and `/health` are wrong)
Reported: 2026-11-23
Reporter: claude (test-gap batch 1, unit U01; workflow run `wf_cf67a8ba-623`)

## Symptom

Music is playing. Wake, command, and the follow-up window opens. A second wake
arrives while that window is still open and its turn ends. Playback is unpaused
once, as it should be, but the orchestrator's playback intent stays
`ListenDucked` under the first window's token instead of going back to
`Playing`. It stays that way through every later wake until a play, stop or
pause command overwrites it.

Nothing is audibly wrong today: every production reader treats `ListenDucked`
and `Playing` alike once the window is closed (`conversation.rs:873`,
`spotify/autoresume.rs:189`). What is wrong is `/health`, which reports a
ducked state while music plays (`server.rs:784`), and the state machine's own
invariant that a closed window leaves `Playing`.

## Cause

- `Conversation::start` mints the new token and sets `current` to it, but only
  writes `ListenDucked { token }` when the intent is `Playing`
  (`crates/radiobox-orchestrator/src/conversation.rs:425`). With a follow-up
  window open the intent is already `ListenDucked { token: first }`, so the old
  token stays in it.
- `end_listen_inner` for the second token sends the unpause, then writes
  `Playing` only if the intent's token equals the token it claimed
  (`conversation.rs:882`). `first != second`, so nothing is written.
- Later calls for the first token return early because `current` is `None`.

## What the spec says (correct; do not edit it)

`openspec/specs/audio-duck-on-wake/spec.md`, scenario
`audio-duck-on-wake/duck-is-restored-once-when-the-follow-up-closes`: when the
follow-up window closes by a reply, by expiry or by a superseding wake, the
duck is restored exactly once and playback returns to its pre-duck level.

## What to build

After a superseding wake's turn ends, the intent is `Playing`, and the restore
still happens exactly once. The likely fix is for `start` to re-key an existing
`ListenDucked` to the new token, keeping its `prior`; check it against the
module's invariants 3 to 5 (the header of `conversation.rs`) before choosing.
A play dispatched during the window must still win (`note_provider_playing`),
and `UserStopped` must still survive a wake.

## Test surface

`crates/radiobox-orchestrator/src/conversation_tests.rs`. Batch 1 wrote
`duck_is_restored_once_when_the_follow_up_closes`: a stub resolver counting
`/unpause`, a real `Conversation` and watchdog, three close paths. The reply
and expiry paths pass. The supersede path is red on
`assert_eq!(conv.intent().await, PlaybackIntent::Playing)`:
`left: ListenDucked { prior: PriorState { provider: Bbc }, token: 1 }`.
The test was withdrawn; rewrite it (no fixed sleeps: poll against a bounded
deadline, `CODING_STANDARDS.md` "no wall-clock synchronisation"), see it red,
fix, mutation-test.

When done, tag the test with the scenario id, record it with
`python3 scripts/spec_trace.py apply` and `promote --method mutation`, and
remove the scenario's line from `.scratch/spec-traceability/SET-ASIDE.tsv`.

## Comments

2026-11-24 (scratch-loop, opus-implementer + adversarial-critic): Fixed the stale duck intent left by a superseding wake.
- Cause: `Conversation::start` set `ListenDucked{token}` only when the intent was `Playing`. With a follow-up window already open, the duck kept the first token, so the end-of-listen CAS on the second token never wrote `Playing`.
- Fix: `start` now re-keys an existing `ListenDucked{prior, ..}` to the new token and keeps `prior`. Every other state is left as it was. This fits invariants 3 to 5: a close or watchdog on the stale first token returns early because `current` has moved on; `note_provider_playing` still overwrites the duck with `Playing`; `UserStopped` is untouched.
- TDD: rewrote `duck_is_restored_once_when_the_follow_up_closes` (wiremock resolver counting POST /unpause, `dry_run=false`, bounded polling, no fixed sleeps). It covers reply, expiry through the real watchdog, and superseding wake; each asserts exactly one /unpause and intent `Playing`, then sends late or stale closes and asserts the count stays 1. The supersede path was red before the fix (`ListenDucked{prior: Bbc, token: 1}`). Added `superseding_wake_keeps_a_play_dispatched_in_the_window` and `superseding_wake_keeps_user_stopped`.
- Tests added: conversation::tests::duck_is_restored_once_when_the_follow_up_closes, conversation::tests::superseding_wake_keeps_a_play_dispatched_in_the_window, conversation::tests::superseding_wake_keeps_user_stopped.
- Mutation testing: 2 mutations inside the diff, all red (reverting the re-key fails the supersede case; dropping the `Playing` write in `end_listen_inner` fails the reply case; double unpause fails on count = 2). Guard test that does not cover this change: superseding_wake_keeps_a_play_dispatched_in_the_window.
- Spec trace: tagged `// spec: audio-duck-on-wake/duck-is-restored-once-when-the-follow-up-closes`; ran `spec_trace.py apply` then `promote --method mutation`; removed the line from SET-ASIDE.tsv; `scan --update-baseline` dropped it from baseline.txt; regenerated TEST-GAPS.md. openspec/specs not edited. The ledger rewrite re-sorted a few unrelated skill-routing rows (order only).
- Gate: make test-local exit 0. Deferred: nothing.
