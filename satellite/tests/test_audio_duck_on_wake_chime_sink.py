"""audio-duck-on-wake: the timer chime rings on the satellite's dedicated chime
sink, the kitchen voice-feedback stream, at full chime volume.

The orchestrator's timer fire sends ``POST /chime/start {"wav_file": ...}``.
Under PipeWire (the production path) the satellite plays that WAV with
``pw-play --media-role=Notification`` and no volume override: the Notification
role is the property the WirePlumber always-kitchen rule pins to the
``kitchen`` sink (the rule itself is pinned by
deploy/_lib/tests/test_audio_duck_on_wake_chime_kitchen_rule.py), so the chime
is on the kitchen speaker whatever zone the content plays in. Only the
subprocess layer is patched; the request goes through the real HTTP server.
"""
from __future__ import annotations

import socket
import threading
import time
from unittest import mock

import pytest
import requests

import audio_playback
import chime
import http_server
from tests.conftest import build_cfg


@pytest.fixture
def chime_dir(tmp_path, monkeypatch):
    d = tmp_path / "chimes"
    d.mkdir()
    (d / "timer-fire.wav").write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(chime, "CHIME_DIR", d)
    monkeypatch.setattr(chime, "CHIME_AUTO_SILENCE_S", 60)
    return d


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _serve(cfg) -> str:
    port = _free_port()
    threading.Thread(
        target=http_server.run_health_server, args=(cfg,), kwargs={"port": port}, daemon=True
    ).start()
    base = f"http://127.0.0.1:{port}"
    deadline = time.monotonic() + 10
    while True:
        try:
            if requests.get(f"{base}/health", timeout=1).status_code == 200:
                return base
        except requests.ConnectionError:
            pass
        assert time.monotonic() < deadline, "satellite HTTP server never came up"
        time.sleep(0.02)


# spec: voice-timers/chime-fires-while-radio-is-playing
# spec: audio-duck-on-wake/chime-fires-while-live-radio-is-playing
# spec: audio-duck-on-wake/chime-fires-while-content-plays-in-the-living-room
def test_chime_start_plays_the_wav_on_the_kitchen_chime_sink_at_full_volume(chime_dir, monkeypatch):
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    base = _serve(build_cfg(warmup_enabled=False, a10_gate_nudge_enabled=False))

    fake_proc = mock.Mock()
    fake_proc.poll.return_value = 0
    fake_proc.wait.return_value = 0
    fake_proc.returncode = 0
    with mock.patch.object(audio_playback.subprocess, "Popen", return_value=fake_proc) as popen, \
         mock.patch.object(chime.sd, "play") as sd_play:
        resp = requests.post(f"{base}/chime/start", json={"wav_file": "timer-fire.wav"}, timeout=5)

    assert resp.status_code == 200
    assert resp.json()["completed"] is True
    assert resp.json()["interrupted"] is False

    # One playback, as a PipeWire voice-feedback stream (the kitchen chime
    # sink) of the requested WAV, with no volume override: full chime volume.
    popen.assert_called_once()
    assert popen.call_args.args[0] == [
        "pw-play",
        "--media-role=Notification",
        str(chime_dir / "timer-fire.wav"),
    ]
    # Never on the content device through PortAudio.
    sd_play.assert_not_called()
