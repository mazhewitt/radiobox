"""Window 1's onset gate: a lower VAD bar for the *start* of the command
(.scratch/family-voice-recognition-gap/01, Finding 4).

Silero scores a far-field higher voice at 0.2-0.6 where a close lower voice
scores 0.85+. At the shared 0.5 threshold with 200 ms consecutive speech
inside the 500 ms no-speech window, window 1 bailed on 13% of higher-voice
real commands (2% for lower voices) and the late boop played over the
speaker. The onset gate lowers the bar for the latch only; once speech has
latched, the end-of-speech tail still uses ``vad_threshold`` so captures
don't run on into background audio.
"""
from __future__ import annotations

import numpy as np
import pytest

import canned
import capture
import config
import detect_loop
import dispatch
import vad_capture
from tests.conftest import build_cfg

CHUNKS_PER_FRAME = capture.FRAME_SAMPLES // capture.VAD_CHUNK_SAMPLES


class _ScriptedVad:
    """Returns one scripted probability per VAD sub-chunk, then 0.0."""

    def __init__(self, probs):
        self._probs = list(probs)

    def process_array(self, _sub):
        return self._probs.pop(0) if self._probs else 0.0


def _frames(n: int = 200):
    return iter([np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(n)])


def _run(probs, **kwargs):
    defaults = dict(
        max_frames=200, tail_ms=300, no_speech_ms=500, threshold=0.5, min_speech_ms=128
    )
    defaults.update(kwargs)
    return vad_capture.vad_endpointed_capture(_frames(), _ScriptedVad(probs), **defaults)


# A higher voice heard from across the room, as replayed from prod clip
# 20261101T192839Z (window 1 bailed in prod with her mid-sentence): above
# 0.35, never 4 chunks in a row above 0.5.
QUIET_VOICE = [0.02, 0.06, 0.39, 0.41, 0.44, 0.45, 0.54, 0.40, 0.42, 0.38, 0.47, 0.41]


def test_quiet_voice_bails_without_onset_threshold():
    _, speech_seen, _, bailed, _ = _run(QUIET_VOICE)
    assert bailed and not speech_seen


def test_quiet_voice_latches_with_onset_threshold():
    _, speech_seen, _, bailed, first_ns = _run(QUIET_VOICE, onset_threshold=0.35)
    assert speech_seen and not bailed
    assert first_ns is not None


def test_onset_threshold_none_is_todays_behaviour():
    assert _run(QUIET_VOICE, onset_threshold=None)[1:4] == _run(QUIET_VOICE)[1:4]


def test_tail_still_uses_vad_threshold_after_onset_latch():
    """After the latch, chunks between onset and vad_threshold are silence
    for the tail, so a 0.4-level background hum ends the capture after
    tail_ms rather than holding it open to the hard cap."""
    hum = [0.4] * 200
    captured, speech_seen, _, bailed, _ = _run(hum, onset_threshold=0.35)
    assert speech_seen and not bailed
    # 4 chunks to latch + 10 tail chunks (300 ms / 32 ms) ~ 14 sub-chunks,
    # i.e. well under the 200-frame hard cap.
    assert len(captured) * CHUNKS_PER_FRAME < 30


def test_silence_still_bails_with_onset_threshold():
    _, speech_seen, _, bailed, _ = _run([0.05] * 40, onset_threshold=0.35)
    assert bailed and not speech_seen


# --- config ----------------------------------------------------------------


def _env(monkeypatch):
    monkeypatch.setenv("RADIOBOX_ORCHESTRATOR_URL", "http://127.0.0.1:9999")
    monkeypatch.setenv("RADIOBOX_WAKE_INPUT", "alsa")


def test_onset_defaults(monkeypatch):
    _env(monkeypatch)
    monkeypatch.delenv("RADIOBOX_WAKE_VAD_ONSET_THRESHOLD", raising=False)
    monkeypatch.delenv("RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS", raising=False)
    cfg = config.load_config()
    assert cfg.vad_onset_threshold == config.DEFAULT_VAD_ONSET_THRESHOLD == 0.35
    assert cfg.vad_onset_min_speech_ms == config.DEFAULT_VAD_ONSET_MIN_SPEECH_MS == 128
    # The shared knobs are unchanged.
    assert cfg.vad_threshold == 0.5
    assert cfg.vad_min_speech_ms == 200


def test_onset_env_overrides(monkeypatch):
    _env(monkeypatch)
    monkeypatch.setenv("RADIOBOX_WAKE_VAD_ONSET_THRESHOLD", "0.5")
    monkeypatch.setenv("RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS", "200")
    cfg = config.load_config()
    assert cfg.vad_onset_threshold == 0.5
    assert cfg.vad_onset_min_speech_ms == 200


# --- wiring: window 1 only ---------------------------------------------------


class _OneShotWakeModel:
    def __init__(self):
        self._fired = False

    def predict(self, frame, **kwargs):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.9}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _FakeOkResponse:
    status_code = 200

    def raise_for_status(self):
        pass

    def json(self):
        return {"result": {}}


def _capture_calls(monkeypatch, cfg, *, boundary=False, boop=True):
    calls: list[dict] = []

    def fake_vad_capture(frames_arg, vad_arg, **kwargs):
        calls.append(kwargs)
        return ([], False, 0, True, None)  # bail every window

    frames = [np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(120)]
    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kw: iter(frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(vad_capture, "vad_endpointed_capture", fake_vad_capture)
        m.setattr(vad_capture, "preroll_tail_has_speech", lambda *a, **k: boundary)
        m.setattr(canned, "late_boop_available", lambda: boop)
        m.setattr(canned, "play_late_boop", lambda *a, **k: None, raising=False)
        detect_loop.run_loop(cfg)
    return calls


def _cfg(**over):
    base = dict(
        vad_tail_ms=300,
        vad_no_speech_ms=500,
        vad_threshold=0.5,
        vad_min_speech_ms=200,
        vad_onset_threshold=0.35,
        vad_onset_min_speech_ms=128,
        vad_preroll_boundary_ms=96,
        vad_prime_from_preroll=True,
    )
    base.update(over)
    return build_cfg(**base)


def test_window1_uses_onset_gate(monkeypatch):
    calls = _capture_calls(monkeypatch, _cfg(), boop=False)
    assert calls[0]["onset_threshold"] == 0.35
    assert calls[0]["min_speech_ms"] == 128
    assert calls[0]["threshold"] == 0.5  # tail unchanged


def test_window1_boundary_relaxation_still_wins(monkeypatch):
    calls = _capture_calls(monkeypatch, _cfg(), boundary=True, boop=False)
    assert calls[0]["min_speech_ms"] == 0
    # A wake word's trailing decay is judged at the shared threshold, as before.
    assert calls[0]["onset_threshold"] is None


def test_later_windows_keep_shared_gate(monkeypatch):
    calls = _capture_calls(monkeypatch, _cfg(), boop=True)
    assert len(calls) >= 2, calls
    for later in calls[1:]:
        assert later.get("onset_threshold") is None
        assert later["min_speech_ms"] == 200


def test_window1_no_speech_grace_defaults_to_800_and_reads_env(monkeypatch):
    # .scratch/satellite-post-wake-endpointing/01
    _env(monkeypatch)
    monkeypatch.delenv("RADIOBOX_WAKE_VAD_NO_SPEECH_MS", raising=False)
    assert config.load_config().vad_no_speech_ms == 800
    monkeypatch.setenv("RADIOBOX_WAKE_VAD_NO_SPEECH_MS", "500")
    assert config.load_config().vad_no_speech_ms == 500
