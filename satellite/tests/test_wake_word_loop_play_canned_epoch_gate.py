"""wake-word-loop: the /play-canned epoch gate, end to end over HTTP.

A stale-epoch request is dropped with a diagnostic naming both epochs and
the server keeps serving; a current-epoch request plays as before with no
stale-epoch diagnostic.
"""
from __future__ import annotations

import logging
import socket
import threading
import time

import pytest
import requests

import audio_playback
import canned
import chime_control
import http_server
from tests.conftest import build_cfg

DEADLINE_S = 5.0
STALE_MARKER = "dropped stale epoch"


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def _wait_until(predicate, what: str) -> None:
    deadline = time.monotonic() + DEADLINE_S
    while time.monotonic() < deadline:
        if predicate():
            return
        time.sleep(0.01)
    raise AssertionError(f"timed out waiting for {what}")


def _server_up(base_url: str) -> bool:
    try:
        requests.get(f"{base_url}/health", timeout=0.5)
    except requests.RequestException:
        return False
    return True


@pytest.fixture
def satellite(monkeypatch, tmp_path):
    """A running loopback server with a recorded (silent) canned player."""
    canned_dir = tmp_path / "canned"
    canned_dir.mkdir()
    wav = canned_dir / "playing_radio_4.wav"
    wav.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(canned, "_CANNED_BY_ID", {"playing_radio_4": wav})

    plays: list = []
    monkeypatch.setattr(
        audio_playback, "_play_wav_blocking",
        lambda path, **kwargs: plays.append((path, kwargs)),
    )
    chimes: list = []
    monkeypatch.setattr(
        chime_control, "play_chime_blocking",
        lambda wav_file, **kwargs: chimes.append(wav_file) or {"played": True},
    )
    port = _free_port()
    threading.Thread(
        target=http_server.run_health_server,
        args=(build_cfg(),),
        kwargs={"port": port},
        daemon=True,
    ).start()
    base_url = f"http://127.0.0.1:{port}"
    _wait_until(lambda: _server_up(base_url), "satellite server to listen")
    yield base_url, wav, plays, chimes
    audio_playback.set_active_epoch(0)


def _stale_records(caplog):
    return [r for r in caplog.records if STALE_MARKER in r.getMessage()]


# spec: wake-word-loop/stale-epoch-playback-request-is-dropped
def test_stale_epoch_request_is_dropped_logged_and_server_stays_up(satellite, caplog):
    base_url, wav, plays, chimes = satellite
    caplog.set_level(logging.DEBUG, logger="radiobox.wakeword")
    audio_playback.set_active_epoch(7)

    resp = requests.post(f"{base_url}/play-canned/playing_radio_4?epoch=3", timeout=2)

    assert resp.status_code == 202
    assert resp.json()["dropped"] == "stale_epoch"
    assert plays == []  # the WAV is not played
    stale = _stale_records(caplog)
    assert len(stale) == 1
    message = stale[0].getMessage()
    assert "request=3" in message and "active=7" in message

    # Still serves current-epoch playback...
    resp = requests.post(f"{base_url}/play-canned/playing_radio_4?epoch=7", timeout=2)
    assert resp.status_code == 202
    assert resp.json() == {"id": "playing_radio_4", "dispatched": True}
    _wait_until(lambda: len(plays) == 1, "current-epoch playback")
    assert plays[0][0] == wav
    # ...and /chime/* requests.
    resp = requests.post(f"{base_url}/chime/start", json={"wav_file": "timer.wav"}, timeout=2)
    assert resp.status_code == 200
    assert chimes == ["timer.wav"]
    resp = requests.post(f"{base_url}/chime/stop", timeout=2)
    assert resp.status_code == 200


# spec: wake-word-loop/current-epoch-playback-is-unaffected-by-the-gate
def test_current_epoch_request_plays_without_stale_diagnostic(satellite, caplog):
    base_url, wav, plays, _ = satellite
    caplog.set_level(logging.DEBUG, logger="radiobox.wakeword")
    audio_playback.set_active_epoch(4)

    resp = requests.post(f"{base_url}/play-canned/playing_radio_4?epoch=4", timeout=2)

    assert resp.status_code == 202
    assert resp.json() == {"id": "playing_radio_4", "dispatched": True}
    _wait_until(lambda: len(plays) == 1, "current-epoch playback")
    path, kwargs = plays[0]
    assert path == wav
    assert kwargs == {"track_result": True, "request_epoch": 4}
    assert _stale_records(caplog) == []
