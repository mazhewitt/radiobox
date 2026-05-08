## 1. Dependency + scaffolding

- [x] 1.1 Add `pysilero-vad>=2.1,<3` to `satellite/pyproject.toml` as a runtime dependency (the `silero-vad-onnx` name in the proposal was a placeholder; pysilero-vad 2.1.x is the real ONNX-based PyPI package and the only line that ships a `py3-none-any` wheel). Run `uv lock` to refresh `satellite/uv.lock`.
- [x] 1.2 Verify that `onnxruntime` (already present transitively via openwakeword) covers the silero wheel's runtime requirement. pysilero-vad 2.1.1 declares `onnxruntime>=1.18,<2`; openwakeword pulls a compatible version. Locked: `pysilero-vad==2.1.1`.

## 2. Capture-loop changes in `satellite/src/wakeword.py`

- [x] 2.1 Extend `Config` with `vad_tail_ms: int` (default 300, env `RADIOBOX_WAKE_VAD_TAIL_MS`), `vad_no_speech_ms: int` (default 1500, env `RADIOBOX_WAKE_VAD_NO_SPEECH_MS`), and `vad_threshold: float` (default 0.5, env `RADIOBOX_WAKE_VAD_THRESHOLD`, undocumented). Update `Config.from_env()` to read them.
- [x] 2.2 Initialise a single `SileroVoiceActivityDetector` instance once in `run_loop()` before the detect loop starts. Warm it with a single zero-buffer call. Reset its LSTM state immediately after each completed capture.
- [x] 2.3 Replace the fixed `for _ in range(capture_frames)` block in the wake branch with a `vad_endpointed_capture()` helper following the design doc's pseudocode. Helper takes the frame iterator, the SileroVAD instance, the hard-cap frame count, and the two timing thresholds; returns `(captured_frames, speech_seen, speech_ms, no_speech_bailed)`.
- [x] 2.4 Surface the new span attributes on `wake.capture`: `vad_endpointed: bool`, `vad_speech_ms: int`, `vad_no_speech_bailed: bool`. Keep the existing `wake_confidence` and `wake_model` attributes. (Required extending `span()` to yield its mutable attrs dict — minor non-breaking refactor.)
- [x] 2.5 In the no-speech-detected branch, log a single `wake.no_speech` diagnostic line at INFO and return to the listening loop without POSTing to `/listen`. Do **not** play the earcon a second time and do **not** call `/listening/start` to unpause — the orchestrator's existing post-listen unpause path already handles the pause-but-no-utterance case via the `listening_start_timeout_s`.

## 3. Health surface

- [x] 3.1 Update `get_health_snapshot()` to include `vad_tail_ms` and `vad_no_speech_ms` alongside the existing `capture_ms` field. Don't surface `vad_threshold` (internal tuning knob).
- [x] 3.2 Update the wakeword `health-check.sh` malformed-response gate so it asserts the new VAD fields alongside `capture_ms`.

## 4. Tests

- [x] 4.1 Added `tests/test_wakeword_vad.py::test_vad_endpoints_before_hard_cap_for_real_utterance`: drives `vad_endpointed_capture()` with the real `sounds/wake-play-radio4.wav` content and asserts the captured frame count is strictly under the 2500 ms gate (passes well under it).
- [x] 4.2 Added `test_vad_no_speech_bailout_on_silence` (helper-level) and `test_run_loop_emits_no_speech_diagnostic` (run_loop level) — silence-only input causes `no_speech_bailed=True`, no `/listen` POST is made, and the `wake.no_speech` diagnostic is emitted at INFO. (No fixture-WAV gap: silence frames are synthesised in-test.)
- [x] 4.3 `make test-local` (`./deploy/test-all.sh local`): satellite python suite **23/23 pass** (4 new VAD + 19 pre-existing). The orchestrator `mcp_contract::listen_wakeword_no_toolcall_stays_silent_even_when_tts_is_enabled` failure exists on the same HEAD without this change applied — pre-existing, not a VAD regression.

## 5. Live verification

- [x] 5.1 Built and deployed to UTM (192.168.64.5) — `make deploy-utm` after bumping `wakeword_image_tag` in `deploy/ansible/inventory/group_vars/laptop_vms.yml` from `v1.0.0-20260430` → `v1.0.0-20260508` (also busted `/tmp/ansible-facts/s1_radiobox-vm` and the cached wakeword tar). All 5 services healthy. `/health` reports `vad_tail_ms: 300`, `vad_no_speech_ms: 1500`. **User-confirmed working on UTM (2026-05-08).**
- [x] 5.2 `make update-pi` ok=85, changed=30. Live mic test on the Chat 50 — user-confirmed passing 2026-05-08.
- [x] 5.3 Pi `/health` reports `vad_tail_ms: 300`, `vad_no_speech_ms: 1500`, `capture_device: plug_C50` visible. `make verify-pi` ok=24, audio-loop checks (arecord/audio-GID/piper-2xx/no-dmix/span-pipeline-active) all green.

## 6. Tuning + close-out

- [x] 6.1 Default `RADIOBOX_WAKE_VAD_TAIL_MS=300` performed well in user manual test on Pi 2026-05-08 — no natural speech was clipped mid-utterance. Default kept at 300.
- [x] 6.2 Updated `project_latency_observability` memory with measured Pi numbers (2026-05-08): "play radio four" 994 ms, "stop" 530 ms; ~3-3.5 s wake-to-music savings on short utterances; next bottleneck is `voice.intent`.
- [x] 6.3 Archived (see step below).
