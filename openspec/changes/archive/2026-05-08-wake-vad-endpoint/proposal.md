## Why

The `pi-asr-spike` change identified the satellite's fixed 4-second post-wake capture window as the dominant source of wake-to-music latency, larger than any ASR-layer optimisation it had been chasing. Today `satellite/src/wakeword.py:43` defines `DEFAULT_CAPTURE_MS = 4000`, and the capture loop blindly fills four seconds of audio after the earcon regardless of how long the user actually spoke. For "Play Radio 4" (~ 700 ms of speech) the satellite waits ~ 3.3 s of silence before it even starts uploading to the orchestrator. Replacing the fixed window with a VAD-endpointed window — stop ~ 300 ms after speech ends, with the existing 4 s as a hard cap — reclaims 2–3 seconds on the warm path with no model swap, no ASR rework, and no protocol change visible to the orchestrator.

The library choice is pre-decided from the spike: **silero-vad-onnx**, ~ 2 MB, runs under `onnxruntime` (already in the satellite's deps). A working reference loop existed in `satellite/spike/run_vertical.py` (now deleted with the spike); the new logic ports the same shape into the production wakeword loop.

## What Changes

- **MODIFIED:** the wake-word-loop capability's "Wake event triggers a fixed-window capture" requirement becomes a VAD-endpointed capture requirement: capture starts after the earcon, stops on a configurable trailing-silence threshold once speech is detected, with the existing `RADIOBOX_WAKE_CAPTURE_MS` (default 4000 ms) acting as a hard cap rather than a fixed length. A new no-speech bail-out aborts dispatch when no speech is detected within a configurable window — see the cap-related scenarios in the delta spec.
- **NEW:** Two satellite environment variables — `RADIOBOX_WAKE_VAD_TAIL_MS` (default 300) for the trailing-silence threshold and `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` (default 1500) for the no-speech bail-out window. Both surface in `/health` alongside the existing `capture_ms` field for parity with `wakeword-packaging` health reporting.
- **NEW (dep):** `silero-vad-onnx` added to `satellite/pyproject.toml`. Loaded once at process start; warmed with a single zero-buffer evaluation before entering the detect loop.
- **CODE:** `satellite/src/wakeword.py` capture loop replaced — the `for _ in range(capture_frames)` block at the wake branch becomes a VAD-endpointed loop. Frames continue to be 80 ms / 1280 samples at 16 kHz; silero is fed concatenated 32 ms / 512-sample sub-frames so it sees its expected input shape. Trace span `wake.capture` gets two new attributes: `vad_endpointed` (bool) and `vad_speech_ms` (the captured-speech duration before silence).
- **NEW (test fixtures):** the spike-era corpus additions already in `sounds/` (`play-1xtra.wav`, `play-radio-1xtra.wav`, `play-six-music-album.wav`, `wake-louder.wav`, `wake-pause.wav`, `wake-play-6-music.wav`) are kept and used as-is; no further recordings required for this change.

**Non-goals:**

- Changing the orchestrator `/listen` contract or any downstream pipeline (Gemma path, resolver, TTS).
- Pre-roll / look-back capture (the explicit "no pre-roll" comment at `satellite/src/wakeword.py:328` stays in force — start strictly after wake).
- Speech-end barge-in for in-progress TTS or playback.
- Wake-word-loop changes for the fixture mode beyond keeping the existing scenario green.

## Capabilities

- **MODIFIED:** `wake-word-loop` — capture window becomes VAD-endpointed and the runtime health payload gains the two new VAD fields (single delta in `specs/wake-word-loop/spec.md`).

## Impact

- **Code:** `satellite/src/wakeword.py` (capture loop and config), `satellite/pyproject.toml` (dep), `satellite/src/wakeword.py` health snapshot helper for the two new env vars.
- **APIs / external surface:** No change to `/listen`, `/listening/start`, or any orchestrator or resolver endpoint. Wakeword `/health` payload gains two optional fields (`vad_tail_ms`, `vad_no_speech_ms`); existing consumers ignore unknown fields.
- **Tests / fixtures:**
  - Existing fixture-mode test (`RADIOBOX_WAKE_INPUT=fixture` against `sounds/wake-play-radio4.wav`) continues to pass — the fixture WAV is bounded so VAD will simply hit end-of-stream and dispatch. Add a regression test that asserts the captured WAV is *shorter* than the historical 4 s window.
  - No new audio recordings required.
- **Deployment:** `satellite/Containerfile` rebuild only. No new container, no Quadlet unit changes.
- **Dependencies:**
  - Add: `silero-vad-onnx` (pinned). Pulls in `onnxruntime` if not already a transitive dep — the satellite already lists `onnxruntime`, so no new toolchain.
  - Remove: none.
- **Risk:**
  - **Trailing-silence threshold too tight** — user pauses mid-sentence and the system endpoints early. Mitigation: 300 ms default is conservative for natural speech rhythm; configurable via `RADIOBOX_WAKE_VAD_TAIL_MS`; UTM/Pi tuning runs are part of the tasks.
  - **VAD false-negative on quiet speech** — silero reports no speech and the loop bails out. Mitigation: `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` default 1500 ms is well above typical speech-onset jitter; the hard cap on `RADIOBOX_WAKE_CAPTURE_MS` still catches anything that slips through.
  - **silero ONNX model load adds startup time** — single load at process start, not per detection; warmup is one zero-buffer call. Wakeword container already accepts a few seconds of cold start (it bakes the OpenWakeWord model at image build time too).

## Exit criterion

The change is done when:

1. `satellite/src/wakeword.py` uses VAD-endpointed capture in `alsa` mode, with the env-var knobs described above.
2. The wake-word-loop fixture round-trip test still passes (round-tripped utterance is shorter than 4 s).
3. A live UTM run dispatches an utterance that ends within ~ 300 ms of speech-end (verified via the existing `wake.capture` span's new `vad_speech_ms` attribute).
4. A live Pi run shows wake-to-`/listen` POST latency at least 2 s lower than the 2026-05-06 baseline for short utterances ("Play Radio 4", "Stop").
5. The wakeword `/health` payload includes the two new VAD fields and the existing health-check tooling stays green.
