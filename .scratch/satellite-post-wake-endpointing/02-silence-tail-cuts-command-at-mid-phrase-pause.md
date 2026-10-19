# Window-1 silence tail (300 ms) cuts a command at a mid-phrase pause: "put eggs on the..."

Status: needs-triage
Priority: low–medium (one observed occurrence. The user re-woke and the retry failed for a separate reason, `.scratch/deferred-ack-then-silence/01`.)
Reported: 2026-10-19
Reporter: Claude (post-deploy check for wake-warmup-boop-race/02. Live turn by Maz.)

Sibling of `01`. 01 is the no-speech bail (window 1 closes after 500 ms when
speech never latches). This one is the other exit: speech **did** latch, and
the 300 ms end-of-speech tail closed the window at a pause inside the command.

## What happened

Turn `36a6fb51-1034-4c77-ab47-b068ba947c2a`, 2026-10-18 (Pi, UTC):

```
17:37:35.004 wake   wake detected confidence=0.962 (verifier 0.9589)
17:37:35.016 wake   wake.capture_open preroll_bytes=20480 (640 ms)
             wake   wake.capture 750 ms: vad_endpointed=true vad_speech_ms=224 wake_to_command_gap_ms=76 no_speech_bailed=false
17:37:36.951 orch   raw_transcript="jarvis, put eggs on the..."   (whisper's own trailing ellipsis)
17:37:37.298 wake   ack.fired_deferred right_you_are.wav
17:37:38.434 orch   scoped shopping-list intent: no tool → no_route_response=teaching (spoken, 9.8 s)
17:37:40.249 wake   user re-wakes over the teaching reply
```

The span named `orch.tts.error` with `ok:true` and 9763 ms is the teaching
backstop spoken through `speak_error`, **not** a TTS failure. The span name is
misleading.

## Why

Window 1 ends after `RADIOBOX_WAKE_VAD_TAIL_MS` of silence once speech has
latched (default `DEFAULT_VAD_TAIL_MS = 300`, `satellite/src/config.py:26`;
loop in `satellite/src/vad_capture.py`). Most of "put eggs on the" was
probably said in one breath with the wake phrase (preroll), then a short
"…shopping list" hesitation exceeded 300 ms. Listen to the clip to confirm.

## Fix candidates

- Use whisper's trailing `...` (truncation marker) as a cheap orchestrator
  signal: open a follow-up window, e.g. "on the…?", instead of routing a
  truncated command to a skill and speaking the teaching backstop.
- Raise the window-1 tail (e.g. 500–700 ms). This has the same measurement
  problem as 01: the clip ends at the cut, so the audio a longer tail would
  have heard is never saved. See 01's Comments for the unblock (record past
  the endpoint).

## Evidence

- NAS clip: `20261018T173735Z_36a6fb51-1034-4c77-ab47-b068ba947c2a_c0.9624.wav`.
- Logs: `podman logs radiobox-wakeword` / `radiobox-orchestrator` on the Pi, 2026-10-18 17:37Z.
