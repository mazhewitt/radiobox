"""audio-duck-on-wake: a wake that paused playback opens capture straight away.

When something was playing, the orchestrator answers `/listening/start` with
`paused: true` (BBC via the resolver, or `source: "spotify"` via the Web
API). The satellite POSTs with the default 500 ms timeout and opens the
VAD-endpointed capture immediately after the reply: no mic frame is consumed
between the reply and the capture, and the capture reads the frames that
follow the wake frame.
"""
from __future__ import annotations

import logging

import numpy as np
import pytest

import ack
import capture
import detect_loop
import dispatch
import vad_capture
from tests.conftest import build_cfg

_PAUSED_REPLIES = {
    "bbc": {"paused": True, "state": "paused", "listen_token": 1, "epoch": 1},
    "spotify": {"paused": True, "source": "spotify", "listen_token": 1, "epoch": 1},
}


# spec: audio-duck-on-wake/wake-detection-while-spotify-is-playing-pauses-via-the-spotify-web-api
# spec: audio-duck-on-wake/wake-detection-pauses-active-playback-before-capture
@pytest.mark.parametrize("provider", ["bbc", "spotify"])
def test_paused_reply_posts_with_default_timeout_then_opens_capture_immediately(
    provider, monkeypatch, caplog
):
    cfg = build_cfg(capture_ms=80, vad_no_speech_ms=200)
    events: list = []

    def frame_source():
        for i in range(6):
            events.append(("frame", i))
            yield np.full(capture.FRAME_SAMPLES, i, dtype=np.int16)

    class FakeModel:
        def predict(self, frame):
            return {"hey_jarvis": 0.9}

        def reset(self):
            pass

    class PausedResponse:
        status_code = 200

        def raise_for_status(self):
            pass

        def json(self):
            return {"ok": True, "result": _PAUSED_REPLIES[provider]}

    def fake_post(url, **kwargs):
        events.append(("post", url, kwargs.get("timeout")))
        return PausedResponse()

    real_capture = vad_capture.vad_endpointed_capture
    captures: list = []

    def spy_capture(frames, vad, **kwargs):
        events.append(("capture_open",))
        result = real_capture(frames, vad, **kwargs)
        captures.append(result[0])
        return result

    with monkeypatch.context() as m:
        m.setattr(capture, "alsa_frames", lambda device, **kwargs: frame_source())
        m.setattr(detect_loop, "Model", lambda wakeword_models: FakeModel())
        m.setattr(dispatch.requests, "post", fake_post)
        m.setattr(vad_capture, "vad_endpointed_capture", spy_capture)
        m.setattr(ack, "play_tick", lambda cfg_arg: None)
        m.setattr(ack, "schedule_deferred_ack", lambda grace_ms, turn_id="": None)
        m.setattr(dispatch, "dispatch_async", lambda *a, **kw: None)

        with caplog.at_level(logging.INFO):
            detect_loop.run_loop(cfg)

    posts = [e for e in events if e[0] == "post"]
    assert posts[0] == ("post", "http://127.0.0.1:9999/listening/start", 0.5)
    assert "listening/start failed" not in caplog.text

    post_index = events.index(posts[0])
    open_index = events.index(("capture_open",))
    assert open_index > post_index, "capture must open after the reply"
    between = [e for e in events[post_index + 1:open_index] if e[0] == "frame"]
    assert between == [], "capture must open without consuming frames first"
    assert captures, "the VAD-endpointed capture ran"
    first_window = [int(frame[0]) for frame in captures[0]]
    assert first_window, "the capture window read mic frames"
    assert first_window == list(range(1, len(first_window) + 1))
