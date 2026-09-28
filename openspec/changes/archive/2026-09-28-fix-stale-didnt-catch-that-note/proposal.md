## Why

The `spoken-response` spec says no code path emits `i-didnt-catch-that.wav` and suggests removing it from the manifest. That is stale: the satellite plays it as the double no-speech-bail cue (`satellite/src/canned.py` `play_didnt_catch_that`, capability `wake-word-loop`). Removing it would silently drop that cue. Source: `.scratch/timer-improvements/06-small-timer-cleanups.md` (decided 2026-09-23).

## What Changes

- Correct the `i-didnt-catch-that` note under "Timer acknowledgements use canned WAVs, not Piper": the WAV stays baked; the orchestrator never emits it, the satellite does.
- Matching comment fix in `crates/radiobox-orchestrator/src/canned_lookup.rs`. No behaviour change.

## Impact

- Affected specs: `spoken-response` (MODIFIED requirement, prose note only).
- Affected code: comment only.
