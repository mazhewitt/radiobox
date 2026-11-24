"""wake-word-loop: the second (after-boop) window also times out, and the
box speaks the double-bail "I didn't catch that" cue, then goes back to
listening for the wake word without a second boop or a third window."""
from __future__ import annotations

import dataclasses
import logging
import time
from pathlib import Path

import numpy as np

import audio_playback
import canned
import capture
import detect_loop
import dispatch
import vad_capture
from tests.conftest import build_cfg


DIDNT_CATCH_WAV = Path("/tmp/fake-i-didnt-catch-that.wav")


class _OneShotWakeModel:
    def __init__(self, events):
        self._fired = False
        self._events = events

    def predict(self, frame):
        self._events.append("predict")
        if not self._fired:
            self._fired = True
            return {"hey_jarvis": 0.99}
        return {"hey_jarvis": 0.0}

    def reset(self):
        pass


class _FakeOkResponse:
    status_code = 200
    text = "ok"

    def raise_for_status(self):
        return None


def _wait_for(predicate, timeout_s=5.0):
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(0.01)
    return predicate()


# spec: wake-word-loop/second-window-also-times-out-and-the-box-speaks-a-double-bail-cue
def test_second_window_timeout_speaks_double_bail_cue_and_rearms(monkeypatch, caplog):
    cfg = dataclasses.replace(
        build_cfg(capture_ms=1000, vad_no_speech_ms=200),
        second_window_no_speech_ms=200,
    )
    # Enough silence for both windows to bail, plus frames left over for the
    # wake detector to run again afterwards.
    frames = [np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(120)]
    events: list = []
    played: list = []

    real_capture = vad_capture.vad_endpointed_capture

    def counting_capture(*a, **kw):
        result = real_capture(*a, **kw)
        events.append(("window", result[3]))
        return result

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kw: iter(frames))
        m.setattr(detect_loop, "Model", lambda wakeword_models: _OneShotWakeModel(events))
        m.setattr(dispatch.requests, "post", lambda url, **kw: _FakeOkResponse())
        m.setattr(dispatch, "dispatch_async", lambda *a, **kw: events.append("dispatch"))
        m.setattr(vad_capture, "vad_endpointed_capture", counting_capture)
        m.setattr(canned, "play_late_boop", lambda: events.append("boop"))
        m.setattr(
            canned,
            "_CANNED_BY_ID",
            {"boop": Path("/tmp/fake-boop.wav"), "i-didnt-catch-that": DIDNT_CATCH_WAV},
        )
        # The canned-ack sink's playback primitive: record what reaches it.
        m.setattr(
            audio_playback,
            "_play_wav_blocking",
            lambda path, **kw: played.append((path, kw)),
        )
        with caplog.at_level(logging.INFO):
            detect_loop.run_loop(cfg)
        assert _wait_for(lambda: len(played) >= 1), "double-bail cue never played"

    # THEN the i-didnt-catch-that WAV plays on the canned-ack sink, once,
    # as an untracked fire-and-forget cue.
    assert played == [(DIDNT_CATCH_WAV, {})], played
    # AND logs wake.no_speech_after_boop at INFO.
    recs = [r for r in caplog.records if "wake.no_speech_after_boop" in r.getMessage()]
    assert len(recs) == 1 and recs[0].levelno == logging.INFO, recs
    # Both windows were no-speech bails; there is no third window and only
    # the one boop that opened the second window.
    windows_opened = [e for e in events if isinstance(e, tuple) and e[0] == "window"]
    assert windows_opened == [("window", True), ("window", True)], events
    assert events.count("boop") == 1, events
    assert "dispatch" not in events, events
    # AND returns to the wake-listening state: the detector runs again on the
    # frames after the second window.
    last_window = max(i for i, e in enumerate(events) if isinstance(e, tuple))
    assert "predict" in events[last_window + 1 :], events
