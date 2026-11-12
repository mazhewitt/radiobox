## Why

Prod 2026-10-18 (`.scratch/satellite-post-wake-endpointing/02`, turn `36a6fb51`): "jarvis, put eggs
on the..." — the 300 ms end-of-speech tail cut the command at a mid-phrase pause and whisper marked
the truncation with a trailing ellipsis. The fragment was routed and failed. 3 of 224 prod transcripts
(2026-10-12 → 2026-11-11) end in `...`; all 3 are real truncations.

## What Changes

- A post-strip transcript ending in `...` or `…` that no deterministic pre-claim takes is NOT routed.
  The orchestrator holds the prefix as a `Continuation` pending and opens a follow-up window
  (`expecting_followup`, no `tts`, no spoken prompt). The truncated capture is recorded as an
  activation (`intent.skill = continuation`).
- The satellite cues a follow-up arm that carries no `tts` with its listening boop: warm-up gate wait,
  boop, 250 ms drain, then the capture (`turn_policy.plan_follow_up_cue`).
- The next capture in that window is joined to the prefix ("put eggs on the" + "shopping list") and
  routed through the full router, pre-claims first. It never goes through the follow-up decider.
- Stop / dismissal / courtesy in the window drop the prefix; expiry and a new wake drop it silently.
- One hop: the joined turn opens no further window (no chained continuation). Its activation records
  the joined command as the transcript.
- Not changed: `RADIOBOX_WAKE_VAD_TAIL_MS` (decided later from `01`'s clip-tail data).

## Impact

Orchestrator (`continuation.rs`, `http/listen/continuation.rs`, `http/listen/follow_up.rs`,
`http/listen/turn_decision.rs` `ContinuationHeld` ending, `skills/mod.rs` split of `route` into
claimed/unclaimed phases), a new `ClarificationKind::Continuation` in `radiobox-voice`, and the
satellite's tts-less follow-up cue (`turn_policy.py`, `follow_up.py`, `windows.py`). No `/listen`
envelope or resolver contract change.

Spec deltas MODIFY "A follow-up reply is resolved by a layered order…" and "Follow-up utterances are
understood as a command first, then in context", built on `follow-up-open-prompt-answer`'s text:
archive that change first, then this one, and diff `openspec/specs/` after each archive.
