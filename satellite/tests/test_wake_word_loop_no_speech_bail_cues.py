"""Wake-loop no-speech bail branches: which cues, windows and POSTs fire.

Drives the real `detect_loop.run_loop` with a one-shot wake model and
scripted frames, stubbing only the audio sinks and the HTTP transport:

  * fixture mode, wake word with no following speech: no late-boop, no
    second window, `wake.no_speech` still logged;
  * alsa double bail (no speech in either window): no tick and no deferred
    ack on either window, `wake.no_speech_after_boop` logged;
  * alsa bail then speech in the after-boop window: `/listen` is
    dispatched and `/listening/cancel` is never POSTed.
"""
from __future__ import annotations

import logging
import wave
from pathlib import Path

import numpy as np
import pytest

import ack
import canned
import capture
import detect_loop
import dispatch
import wakeword
import windows
from tests.conftest import build_cfg

RADIO4_WAV = Path(__file__).resolve().parents[2] / "sounds" / "wake-play-radio4.wav"


class _OneShotWakeModel:
    """Wake-detect model: fires on the first frame, then stays silent."""

    def __init__(self):
        self._fired = False

    def predict(self, frame):
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _OkResponse:
    status_code = 200
    text = "ok"

    def raise_for_status(self):
        return None

    def json(self):
        return {"result": {"paused": True, "listen_token": 7}}


def _silence(n: int) -> list[np.ndarray]:
    return [np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(n)]


def _stub_cues(m, events: list) -> None:
    m.setattr(canned, "play_late_boop", lambda: events.append("late_boop"))
    m.setattr(
        canned, "play_didnt_catch_that", lambda: events.append("didnt_catch")
    )
    m.setattr(ack, "play_tick", lambda cfg_arg: events.append("tick"))
    m.setattr(
        ack,
        "schedule_deferred_ack",
        lambda grace_ms, turn_id="": events.append(("schedule", grace_ms)),
    )
    # Boop asset present, so only the input mode decides whether the second
    # window may open.
    m.setattr(canned, "_CANNED_BY_ID", {"boop": Path("/tmp/fake-boop.wav")})


# spec: wake-word-loop/late-boop-suppressed-in-fixture-mode
def test_fixture_wake_only_bail_opens_no_second_window_and_logs_no_speech(
    monkeypatch, tmp_path, caplog
):
    silence_wav = tmp_path / "wake-only.wav"
    with wave.open(str(silence_wav), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(capture.SAMPLE_RATE)
        wf.writeframes(
            np.zeros(capture.SAMPLE_RATE * 2, dtype=np.int16).tobytes()
        )
    cfg = build_cfg(
        input_mode="fixture", fixture_path=silence_wav, vad_no_speech_ms=200
    )
    events: list = []

    def spy_second_window(*args, **kwargs):
        events.append("second_window")

    def fake_dispatch(*args, **kwargs):
        events.append("dispatch")

    caplog.set_level(logging.INFO)
    with monkeypatch.context() as m:
        _stub_cues(m, events)
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(windows, "_run_second_window", spy_second_window)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        m.setattr(dispatch, "dispatch_async", fake_dispatch)
        detect_loop.run_loop(cfg)

    assert "late_boop" not in events, events
    assert "second_window" not in events, events
    assert "dispatch" not in events, events
    assert any("wake.no_speech " in r.getMessage() for r in caplog.records), [
        r.getMessage() for r in caplog.records
    ]


# spec: wake-word-loop/no-cues-on-no-speech-bail-branches
def test_alsa_double_bail_plays_no_tick_or_ack_and_logs_no_speech_after_boop(
    monkeypatch, caplog
):
    cfg = build_cfg(capture_ms=1000, vad_no_speech_ms=200)
    events: list = []

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _OkResponse()

    def fake_dispatch_async(*args, **kwargs):
        events.append("dispatch")

    caplog.set_level(logging.INFO)
    with monkeypatch.context() as m:
        _stub_cues(m, events)
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(_silence(80)))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        detect_loop.run_loop(cfg)

    messages = [r.getMessage() for r in caplog.records]
    # Both windows bailed: the first one's bail is what fired the boop.
    assert any("wake.no_speech " in msg for msg in messages), messages
    assert events.count("late_boop") == 1, events
    assert any("wake.no_speech_after_boop" in msg for msg in messages), messages
    assert "dispatch" not in events, events
    assert "tick" not in events, events
    assert not any(isinstance(e, tuple) and e[0] == "schedule" for e in events), (
        events
    )


# spec: wake-word-loop/successful-second-window-dispatch-does-not-trigger-listening-cancel
def test_alsa_second_window_dispatch_posts_no_listening_cancel(monkeypatch):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")
    cfg = build_cfg(capture_ms=4000, vad_no_speech_ms=200)
    with wave.open(str(RADIO4_WAV), "rb") as wf:
        speech_pcm = np.frombuffer(wf.readframes(wf.getnframes()), dtype=np.int16)
    speech_frames = [
        speech_pcm[i : i + capture.FRAME_SAMPLES].copy()
        for i in range(
            0, len(speech_pcm) - capture.FRAME_SAMPLES + 1, capture.FRAME_SAMPLES
        )
    ]
    # Six silent frames trip the first window's 200 ms no-speech bail; the
    # speech then lands in the after-boop window.
    all_frames = _silence(6) + speech_frames
    events: list = []

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _OkResponse()

    def fake_dispatch_async(*args, **kwargs):
        events.append("dispatch")

    with monkeypatch.context() as m:
        _stub_cues(m, events)
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(all_frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        detect_loop.run_loop(cfg)

    assert events.count("late_boop") == 1, events
    assert events.count("dispatch") == 1, events
    assert "didnt_catch" not in events, events
    assert not any(
        isinstance(e, tuple) and e[0] == "post" and e[1].endswith("/listening/cancel")
        for e in events
    ), events
