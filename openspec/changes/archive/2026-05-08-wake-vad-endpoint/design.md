# Design: VAD-endpointed wake capture

## Context

Today's wake → upload sequence in `satellite/src/wakeword.py`:

```
detect() above threshold  →  /listening/start (pause)  →  earcon  →  for _ in range(capture_frames): captured.append(next(frames))  →  encode WAV  →  POST /listen
```

`capture_frames = (capture_ms * SAMPLE_RATE) // (FRAME_SAMPLES * 1000)` is computed once from `RADIOBOX_WAKE_CAPTURE_MS` (default 4000). The loop runs unconditionally — there's no acoustic feedback that lets it cut short.

After this change the same sequence becomes:

```
detect()  →  /listening/start  →  earcon  →  vad_endpointed_capture(max_ms=4000, tail_ms=300, no_speech_ms=1500)  →  if speech: encode + POST  else: bail with a diagnostic span attribute
```

## Frame plumbing

The existing producer (`alsa_frames`) yields 80 ms / 1280-sample int16 mono frames. silero-vad-onnx wants 32 ms / 512-sample frames at 16 kHz. Three options:

1. **Re-shape inside the capture loop** — concatenate incoming frames into a rolling buffer, pop 512-sample sub-frames for silero, feed the original 80 ms frames into the captured-WAV bytes. Chosen approach. Keeps `alsa_frames` unchanged (so OpenWakeWord pre-detect still gets the size it expects) and isolates VAD adaptation to the post-wake branch.
2. Re-shape at the producer — would force a 512-sample chunk size on OpenWakeWord too, which violates its 80 ms recommendation.
3. Run silero on the 1280-sample frame directly — silero does support arbitrary chunks but its recommended cadence is 32 ms; under-sampling makes the tail-silence detection laggy.

## VAD initialisation

silero is a stateful streaming model (it carries an LSTM hidden state across calls). We instantiate it once at process start, **before** the detect loop, and call it once with a zero buffer to warm the ONNX session. We *reset its state* immediately after each wake-event capture completes, so the next utterance starts fresh. State reset is cheap (one method call); not resetting causes subtle false-positive carryover when the user retriggers within a couple seconds.

silero's API surface (via `silero-vad-onnx`):

- `model = SileroVAD()` — loads ONNX weights; ~100 ms cold.
- `prob = model(chunk_512_f32, sample_rate)` — returns speech probability ∈ [0, 1].
- `model.reset_states()` — zero the LSTM state.

We threshold at `prob >= 0.5` (silero's documented default for is_speech). Configurable via `RADIOBOX_WAKE_VAD_THRESHOLD` if we ever need to tune it; not surfaced in /health.

## Capture-loop pseudocode

```python
def vad_endpointed_capture(frames_iter, vad, max_frames, tail_ms, no_speech_ms):
    sub_frame_samples = 512  # 32ms at 16kHz
    tail_sub_frames = ceil(tail_ms / 32)
    no_speech_sub_frames = ceil(no_speech_ms / 32)

    captured = []
    pending = np.empty(0, dtype=np.int16)
    silence_run = 0
    speech_seen = False
    speech_sub_frames = 0
    sub_frames_seen = 0

    for _ in range(max_frames):
        try: frame = next(frames_iter)
        except StopIteration: break
        captured.append(frame.copy())
        pending = np.concatenate([pending, frame])
        # Drain 512-sample sub-frames into silero
        while pending.size >= sub_frame_samples:
            sub = pending[:sub_frame_samples].astype(np.float32) / 32768.0
            pending = pending[sub_frame_samples:]
            sub_frames_seen += 1
            prob = vad(sub, SAMPLE_RATE)
            if prob >= 0.5:
                speech_seen = True
                speech_sub_frames += 1
                silence_run = 0
            elif speech_seen:
                silence_run += 1
                if silence_run >= tail_sub_frames:
                    return captured, True, speech_sub_frames * 32
            else:
                if sub_frames_seen >= no_speech_sub_frames:
                    return captured, False, 0
    # Hit the hard cap or end-of-stream
    return captured, speech_seen, speech_sub_frames * 32
```

Returns `(captured_frames, speech_was_detected, speech_ms)`. Caller dispatches when `speech_was_detected` is true; otherwise logs a `wake.no_speech` diagnostic and returns to listen state without POSTing.

## Span attributes

The existing `wake.capture` span gains:

- `vad_endpointed: bool` — true if we returned because of trailing silence; false if we hit the hard cap or end-of-stream.
- `vad_speech_ms: int` — speech-detected duration (independent of trailing-silence padding).
- `vad_no_speech_bailed: bool` — true if we returned because no speech was ever detected.

Existing attributes (`wake_confidence`, `wake_model`) remain.

## Health snapshot

`Config` gains two `int` fields: `vad_tail_ms` (default 300) and `vad_no_speech_ms` (default 1500). Both are read from env in `Config.from_env()` and emitted in `get_health_snapshot()`. The wake-word-loop spec delta calls these out so the health-check tool can assert their presence.

## Fixture mode

Fixture mode (`RADIOBOX_WAKE_INPUT=fixture`) feeds frames from a WAV file. When the fixture stream ends mid-capture, the existing code logs "stream ended mid-capture, dispatching partial window". The new code preserves that — `StopIteration` ends the loop and returns `speech_seen` based on whatever VAD saw before EOF. Existing fixture WAVs (`sounds/wake-play-radio4.wav` etc.) contain real speech, so VAD will report speech and dispatch.

## Tunable knob summary

| Env var | Default | Purpose |
| --- | --- | --- |
| `RADIOBOX_WAKE_CAPTURE_MS` | 4000 | Hard cap (was: fixed length). Unchanged default; semantics changed. |
| `RADIOBOX_WAKE_VAD_TAIL_MS` | 300 | Trailing-silence threshold to end capture after speech. New. |
| `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` | 1500 | Bail-out window if no speech detected after wake. New. |
| `RADIOBOX_WAKE_VAD_THRESHOLD` | 0.5 | silero speech-probability threshold. New, undocumented unless tuning needed. |

## Deployment

The satellite container build rebuilds via `make update-pi` / `make deploy-utm`. silero ONNX weights ship inside the `silero-vad-onnx` wheel — no additional `RUN` step in `Containerfile` needed. Image size grows by ~ 2 MB plus any onnxruntime overhead already present.

## Rollback

This change is purely additive in `satellite/src/wakeword.py` and reversible by setting `RADIOBOX_WAKE_VAD_TAIL_MS` and `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` to a value larger than `RADIOBOX_WAKE_CAPTURE_MS` — both VAD branches then become unreachable and the loop falls back to the hard cap, restoring the original fixed-window behaviour without redeploying.
