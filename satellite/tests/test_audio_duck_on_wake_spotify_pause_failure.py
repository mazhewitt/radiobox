"""audio-duck-on-wake: a failed Spotify pause does not hold up the wake turn.

When the orchestrator's Spotify pause fails it answers `/listening/start`
with `{paused: false, source: "spotify"}`. The satellite must open capture
straight after that reply, exactly as it does after a successful pause.
"""
from __future__ import annotations

import logging

import numpy as np
import requests

import capture
import detect_loop
import warmup
from tests.conftest import build_cfg


# spec: audio-duck-on-wake/spotify-pause-failure-does-not-fail-listening-start
def test_wake_opens_capture_after_spotify_pause_failed_reply(monkeypatch, caplog):
    posts: list[str] = []

    class _Resp:
        status_code = 200
        text = ""

        def raise_for_status(self):
            pass

        def json(self):
            return {"ok": True, "result": {
                "paused": False, "source": "spotify",
                "listen_token": 1, "epoch": 1}}

    def _post(url, **kwargs):
        posts.append(url)
        return _Resp()

    class _Model:
        def predict(self, frame):
            return {"hey_jarvis": 0.9}

        def reset(self):
            pass

    monkeypatch.setattr(requests, "post", _post)
    monkeypatch.setattr(warmup, "start_warmup", lambda cfg: None)
    monkeypatch.setattr(warmup, "stop_warmup", lambda: False)
    monkeypatch.setattr(
        capture, "alsa_frames",
        lambda device, **k: iter(
            [np.zeros(capture.FRAME_SAMPLES, dtype=np.int16) for _ in range(3)]),
    )
    monkeypatch.setattr(detect_loop, "Model", lambda wakeword_models: _Model())

    cfg = build_cfg(input_mode="alsa", capture_ms=80, vad_no_speech_ms=200)
    with caplog.at_level(logging.INFO):
        detect_loop.run_loop(cfg)

    start_url = f"{cfg.orchestrator_url}/listening/start"
    assert start_url in posts, f"wake must POST /listening/start; got {posts}"
    opened = [r for r in caplog.records if "wake.capture_open" in r.getMessage()]
    assert opened, "capture must open after the paused:false spotify reply"
    # Nothing else is POSTed between /listening/start and capture opening.
    assert posts.index(start_url) == 0
