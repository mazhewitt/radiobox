## Why

Window 1 bailed after 500 ms of no speech, closing capture on people who pause
after "hey jarvis" and playing the late boop over them
(`.scratch/satellite-post-wake-endpointing/01`). Bailed clips ended at the bail
point, so the audio a longer grace would have heard was never saved and the
right value could not be measured offline.

## What Changes

- `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` default 500 -> 800 ms, now rendered from
  inventory (`wake_vad_no_speech_ms: "800"` in group_vars/all.yml). Window 1
  only: the after-boop and follow-up windows keep
  `max(vad_no_speech_ms, second_window_no_speech_ms)` = 6000 ms.
- Wake clips (corpus tooling, not spec'd) now hold 2 s preroll + window 1 +
  1500 ms of mic audio after window 1 ends (either exit), taken from frames the
  loop already reads; a RIFF LIST/INFO ICMT comment records
  `window1_end_samples`. Dispatch, late boop, window 2 and the ASR payload are
  unchanged.
- The tail continues through the per-turn ghost-wake flush: audio the flush
  drops (the capture generator's unyielded remainder, then the queued
  chunks) is handed to the pending tail in capture order, so the clip has no
  splice right after window 1. The detector still never sees it.
- Clip consumers in `tools/turn_audit` (nightly audit ground truth ->
  `failure:vad-bail` / `failure:asr-divergence`, the ASR eval set's
  `trim_wav`, `wake_replay.clip_samples`) cut each clip at
  `window1_end_samples` (`clips.window1_wav`), so audit buckets, the ASR
  eval and the replay-fidelity gate keep meaning "preroll + window 1".
  Pre-tail clips (no marker) are read unchanged. Tail analysis opts in
  (`include_tail=True`).
- `RADIOBOX_WAKE_VAD_TAIL_MS` (300 ms) is NOT changed (sibling issue 02).

## Risk / Rollback

Late boop ~300 ms later for a user who waits. Rollback: set
`wake_vad_no_speech_ms` back to "500" and redeploy.

## Ordering

This delta restates "Wake event triggers a VAD-endpointed capture" from the
`window1-onset-gate-for-quieter-voices` change. Archive that one first.
