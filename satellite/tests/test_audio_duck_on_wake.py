"""audio-duck-on-wake: a wake during a firing chime on the aplay backend.

aplay has no live volume control, so the orchestrator's `/chime/duck`
degrades to silencing the chime via the `/chime/stop` mechanism; the
post-listen `/chime/restore` must then be a no-op (the chime does not
restart from the beginning). The wake turn POSTs `/listening/start` and
opens capture straight after a `{paused: false, chime_ducked: true}` reply.
"""
from __future__ import annotations

import logging
import subprocess
from unittest import mock

import numpy as np
import pytest
import requests

import capture
import chime
import chime_control
import detect_loop
import warmup
from tests.conftest import build_cfg


@pytest.fixture
def aplay_chime_firing(monkeypatch):
    """A chime in flight on the aplay backend: a live subprocess in the
    `_chime_process` slot and no sounddevice playback."""
    proc = mock.Mock(spec=subprocess.Popen)
    proc.poll.return_value = None  # still running
    monkeypatch.setattr(chime, "_chime_process", proc)
    monkeypatch.setattr(chime, "_chime_sd_active", False)
    monkeypatch.setattr(chime, "_chime_sd_arr", None)
    monkeypatch.setattr(chime, "_chime_sd_rate", None)
    monkeypatch.setattr(chime, "_chime_sd_attenuation_db", 0.0)
    return proc


# spec: audio-duck-on-wake/wake-detection-during-a-firing-chime-silences-the-chime-aplay-backend
def test_aplay_chime_duck_silences_via_stop_and_restore_is_a_no_op(
    aplay_chime_firing, monkeypatch
):
    sd_play = mock.Mock()
    monkeypatch.setattr(chime_control.sd, "play", sd_play)
    monkeypatch.setattr(chime_control.sd, "stop", mock.Mock())
    stop_spy = mock.Mock(wraps=chime_control.stop_chime)
    monkeypatch.setattr(chime_control, "stop_chime", stop_spy)
    popen = mock.Mock()
    monkeypatch.setattr(subprocess, "Popen", popen)

    # The orchestrator's duck instruction, as the satellite receives it.
    assert chime_control.attenuate_chime(20.0) is True

    # No live volume on aplay: the chime is silenced via stop_chime.
    stop_spy.assert_called_once_with()
    aplay_chime_firing.kill.assert_called_once_with()
    sd_play.assert_not_called()

    # The aplay process is now gone; the post-listen restore is a no-op and
    # nothing restarts the chime from the beginning.
    aplay_chime_firing.poll.return_value = -9
    assert chime_control.restore_chime() is False
    sd_play.assert_not_called()
    popen.assert_not_called()
    aplay_chime_firing.kill.assert_called_once_with()


# spec: audio-duck-on-wake/wake-detection-during-a-firing-chime-silences-the-chime-aplay-backend
def test_wake_during_chime_posts_listening_start_and_opens_capture(
    monkeypatch, caplog
):
    posts: list[str] = []

    class _Resp:
        status_code = 200
        text = ""

        def raise_for_status(self):
            pass

        def json(self):
            return {"ok": True, "result": {
                "paused": False, "chime_ducked": True, "epoch": 1}}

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
    assert opened, "capture must open after the chime_ducked response"
    # /listening/start is the turn's first orchestrator call: capture opens
    # straight after it, before anything else is POSTed.
    assert posts.index(start_url) == 0
