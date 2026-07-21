# Late-boop waits for the amplifier gate on cold turns

## Why

First wake after >20 min idle: the late-boop fired ~0.5–0.8 s after detect,
while the A10 line-in signal-sense gate was still opening (~1–2 s of signal
needed). The cue was inaudible, the user kept waiting for it, the 3 s
after-boop window expired, and the turn was silently abandoned
(`.scratch/wake-warmup-boop-race/01`, prod turn e30056c6, 2026-07-14).
Triage decision 2026-07-21: gate the boop on warm-up completion + the
gate-open lead-in; the audible-bail re-prompt option was rejected.

## What changes

- On a no-speech bail while the speaker warm-up poke is still in flight
  (cold turn), the satellite defers the late-boop until
  `min(WARMUP_LEAD_IN_MS, WARMUP_MAX_LEAD_IN_MS)` has elapsed from the
  warm-up's start — reusing the speaker-warmup spec's existing lead-in
  constants, no new knobs.
- The lead-in clock is cumulative across superseding wakes: a re-wake that
  restarts the poke preserves the original start stamp (the poke has played
  continuously), so rapid retries don't each pay a fresh full wait.
- The second window's no-speech clock starts from the boop's actual play.
- Warm turns (warm-up ended, skipped, or never started) add zero delay.

## Impact

- Affected spec: `wake-word-loop` (Late-boop requirement + two new
  scenarios). `speaker-warmup` unchanged — its lead-in model is reused.
- Affected code: `satellite/src/wakeword.py` (`_warmup_started_ns`,
  `warmup_gate_wait_ns()`, `_run_second_window` ordering, supersede-path
  clock preservation), tests in `satellite/tests/test_wakeword_warmup.py`.
- Physical-Pi audibility validation on a genuinely cold A10 gate remains
  open in the .scratch issue.
