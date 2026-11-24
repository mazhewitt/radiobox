"""Wake-loop first-window no-speech bail with the late-boop asset missing.

Drives the real `detect_loop.run_loop` with a scripted wake model and
silent frames, stubbing only the audio sinks and the HTTP transport:

  * alsa mode, boop asset missing: the first-window bail POSTs
    `/listening/cancel` straight away, opens no second window, and the
    loop goes back to wake listening (a later wake is detected again);
  * fixture mode: a first-window bail POSTs no cancel (and no start).
"""
from __future__ import annotations

import logging
import wave

import numpy as np

import ack
import canned
import capture
import detect_loop
import dispatch
import wakeword
import windows
from tests.conftest import build_cfg


class _ScriptedWakeModel:
    """Wake-detect model: fires on the listed predict() calls only."""

    def __init__(self, fire_on: set[int]):
        self._fire_on = fire_on
        self._calls = 0

    def predict(self, frame):
        call = self._calls
        self._calls += 1
        return {"hey_jarvis": 0.99 if call in self._fire_on else 0.0}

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


def _stub_cues_boop_missing(m, events: list) -> None:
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
    # No boop asset: the late boop is suppressed.
    m.setattr(canned, "_CANNED_BY_ID", {})


def _posts_to(events: list, suffix: str) -> list:
    return [
        e for e in events
        if isinstance(e, tuple) and e[0] == "post" and e[1].endswith(suffix)
    ]


# spec: wake-word-loop/first-window-no-speech-posts-cancel-when-late-boop-is-suppressed
def test_alsa_first_bail_with_boop_missing_cancels_and_returns_to_listening(
    monkeypatch, caplog
):
    cfg = build_cfg(capture_ms=1000, vad_no_speech_ms=200)
    events: list = []

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _OkResponse()

    def spy_second_window(*args, **kwargs):
        events.append("second_window")

    def fake_dispatch_async(*args, **kwargs):
        events.append("dispatch")

    caplog.set_level(logging.INFO)
    with monkeypatch.context() as m:
        _stub_cues_boop_missing(m, events)
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: iter(_silence(120)))
        # A second wake well after the first bail proves the loop went back
        # to wake listening.
        m.setattr(
            detect_loop,
            "Model",
            lambda wakeword_models: _ScriptedWakeModel({0, 60}),
        )
        m.setattr(windows, "_run_second_window", spy_second_window)
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(dispatch, "dispatch_async", fake_dispatch_async)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        detect_loop.run_loop(cfg)

    starts = _posts_to(events, "/listening/start")
    cancels = _posts_to(events, "/listening/cancel")
    assert len(starts) == 2, events
    assert len(cancels) == 2, events
    # Each start is followed by its cancel before the next wake's start.
    paths = [
        e[1].rsplit("/listening", 1)[-1]
        for e in events
        if isinstance(e, tuple) and e[0] == "post"
    ]
    assert paths == ["/start", "/cancel", "/start", "/cancel"], events
    assert "second_window" not in events, events
    assert "late_boop" not in events, events
    assert "dispatch" not in events, events
    assert any(
        "wake.no_speech " in r.getMessage() for r in caplog.records
    ), [r.getMessage() for r in caplog.records]


# spec: wake-word-loop/first-window-no-speech-posts-cancel-when-late-boop-is-suppressed
def test_fixture_first_bail_posts_no_cancel_and_returns(monkeypatch, tmp_path):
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

    def fake_post(url, **kwargs):
        events.append(("post", url))
        return _OkResponse()

    def spy_second_window(*args, **kwargs):
        events.append("second_window")

    def fake_dispatch(*args, **kwargs):
        events.append("dispatch")

    with monkeypatch.context() as m:
        _stub_cues_boop_missing(m, events)
        m.setattr(
            detect_loop, "Model", lambda wakeword_models: _ScriptedWakeModel({0})
        )
        m.setattr(windows, "_run_second_window", spy_second_window)
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(dispatch, "dispatch", fake_dispatch)
        m.setattr(dispatch, "dispatch_async", fake_dispatch)
        m.setattr(wakeword.time, "sleep", lambda _s: None)
        detect_loop.run_loop(cfg)

    assert _posts_to(events, "/listening/cancel") == [], events
    assert _posts_to(events, "/listening/start") == [], events
    assert "second_window" not in events, events
    assert "late_boop" not in events, events
    assert "dispatch" not in events, events
