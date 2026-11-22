# A wake that supersedes an open follow-up window leaves the playback intent stuck at "ducked"

Status: ready-for-agent (2026-11-23 — one cause, orchestrator-only, offline-verifiable; a failing test already exists in outline, see Test surface)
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
