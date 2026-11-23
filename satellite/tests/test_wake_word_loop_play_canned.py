"""wake-word-loop: the loopback /play-canned/<id> endpoint, end to end over HTTP.

Playback is replaced by a fake `_play_wav_blocking` that blocks until the test
releases it, so "the WAV is still playing" is a real, observable state rather
than a timing assumption.
"""
from __future__ import annotations

import logging
import socket
import threading
import time
from unittest import mock

import pytest
import requests

import audio_playback
import canned
import chime
import chime_control
import http_server
from tests.conftest import build_cfg

DEADLINE_S = 5.0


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
    """A running loopback server with a two-entry canned manifest."""
    canned_dir = tmp_path / "canned"
    canned_dir.mkdir()
    lookup = {}
    for phrase_id in ("playing_radio_4", "stopped"):
        path = canned_dir / f"{phrase_id}.wav"
        path.write_bytes(b"RIFF" + b"\x00" * 40)
        lookup[phrase_id] = path
    monkeypatch.setattr(canned, "_CANNED_BY_ID", lookup)
    audio_playback.set_active_epoch(0)

    port = _free_port()
    threading.Thread(
        target=http_server.run_health_server,
        args=(build_cfg(),),
        kwargs={"port": port},
        daemon=True,
    ).start()
    base_url = f"http://127.0.0.1:{port}"
    _wait_until(lambda: _server_up(base_url), "satellite server to listen")
    return base_url, lookup


@pytest.fixture
def blocking_playback(monkeypatch):
    """Replace the canned-ack sink player with one that blocks until released.

    Like `_run_playback_command` with `track_result=True`, the fake registers
    a (mock) subprocess in the result slot for the life of the play, so a
    stop that reaches the canned WAV's process is visible as a `kill` call.
    """
    release = threading.Event()
    plays: list[dict] = []

    def fake_play(path, **kwargs):
        proc = mock.Mock()
        proc.poll.return_value = None  # still running
        with audio_playback._result_lock:
            audio_playback._result_process = proc
        plays.append({
            "path": path,
            "kwargs": kwargs,
            "thread": threading.current_thread(),
            "proc": proc,
        })
        try:
            release.wait(DEADLINE_S)
        finally:
            with audio_playback._result_lock:
                if audio_playback._result_process is proc:
                    audio_playback._result_process = None

    monkeypatch.setattr(audio_playback, "_play_wav_blocking", fake_play)
    yield plays, release
    release.set()


@pytest.fixture
def running_chime():
    proc = mock.Mock()
    proc.poll.return_value = None  # still running
    with chime._chime_lock:
        chime._chime_process = proc
        chime._chime_sd_active = False
    yield proc
    with chime._chime_lock:
        chime._chime_process = None


# spec: wake-word-loop/known-canned-id-is-dispatched-and-returns-immediately
def test_known_canned_id_is_dispatched_in_background_and_server_stays_available(
    satellite, blocking_playback, running_chime
):
    base_url, lookup = satellite
    plays, release = blocking_playback
    session = requests.Session()
    # Warm the connection path so the timed request measures the handler.
    session.get(f"{base_url}/health", timeout=2)

    started = time.perf_counter()
    resp = session.post(f"{base_url}/play-canned/playing_radio_4", timeout=2)
    elapsed_ms = (time.perf_counter() - started) * 1000

    assert resp.status_code == 202
    assert resp.json() == {"id": "playing_radio_4", "dispatched": True}
    assert elapsed_ms < 50, f"/play-canned took {elapsed_ms:.1f} ms"

    _wait_until(lambda: len(plays) == 1, "canned WAV playback to start")
    play = plays[0]
    assert play["path"] == lookup["playing_radio_4"]
    # The canned-ack sink player, handle-tracked as a result playback.
    assert play["kwargs"] == {"track_result": True, "request_epoch": 0}
    assert play["thread"] is not threading.main_thread()
    assert play["thread"].name == "radiobox-canned-playing_radio_4"
    assert play["thread"].daemon is True

    # The WAV is still playing (the fake player is blocked) ...
    assert play["thread"].is_alive()
    # ... and the satellite still serves /play-canned and /chime/*.
    again = session.post(f"{base_url}/play-canned/stopped", timeout=2)
    assert again.status_code == 202
    assert again.json() == {"id": "stopped", "dispatched": True}
    chime_stop = session.post(f"{base_url}/chime/stop", timeout=2)
    assert chime_stop.status_code == 200
    assert play["thread"].is_alive()

    release.set()
    _wait_until(lambda: not play["thread"].is_alive(), "playback thread to finish")


# spec: wake-word-loop/canned-playback-runs-concurrently-with-an-in-flight-chime
def test_canned_playback_runs_concurrently_with_an_in_flight_chime(
    satellite, blocking_playback, running_chime, monkeypatch
):
    # Subprocess backends for both chime and canned WAV (pw-play in
    # PIPEWIRE_MODE, the production path; aplay otherwise).
    base_url, lookup = satellite
    plays, release = blocking_playback
    global_sd_stop = mock.Mock()
    monkeypatch.setattr(chime_control.sd, "stop", global_sd_stop)
    result_stops: list = []
    real_stop_result = audio_playback.stop_result_playback
    monkeypatch.setattr(
        audio_playback,
        "stop_result_playback",
        lambda: result_stops.append(True) or real_stop_result(),
    )

    resp = requests.post(f"{base_url}/play-canned/stopped", timeout=2)

    assert resp.status_code == 202
    assert resp.json() == {"id": "stopped", "dispatched": True}
    _wait_until(lambda: len(plays) == 1, "canned WAV playback to start")
    canned_thread = plays[0]["thread"]
    canned_proc = plays[0]["proc"]
    assert plays[0]["path"] == lookup["stopped"]
    assert plays[0]["kwargs"] == {"track_result": True, "request_epoch": 0}
    # The chime on its own sink was not interrupted by the canned dispatch.
    running_chime.kill.assert_not_called()
    assert canned_thread.is_alive()

    stop = requests.post(f"{base_url}/chime/stop", timeout=2)

    assert stop.status_code == 200
    # /chime/stop interrupts the chime ...
    running_chime.kill.assert_called_once()
    # ... and only the chime: the canned WAV's process is not killed, no
    # global sounddevice stop is issued, and the canned WAV keeps playing.
    canned_proc.kill.assert_not_called()
    global_sd_stop.assert_not_called()
    assert result_stops == []
    assert audio_playback._result_process is canned_proc
    assert canned_thread.is_alive()

    release.set()
    _wait_until(lambda: not canned_thread.is_alive(), "playback thread to finish")


# spec: wake-word-loop/unknown-canned-id-returns-404
def test_unknown_canned_id_returns_404_plays_nothing_and_logs_no_warning(
    satellite, monkeypatch, caplog
):
    base_url, _ = satellite
    plays: list = []
    monkeypatch.setattr(
        audio_playback, "_play_wav_blocking", lambda path, **kwargs: plays.append(path)
    )
    canned._CUE_MISSING_WARNED.discard("playing_radio_99")
    caplog.set_level(logging.DEBUG)

    resp = requests.post(f"{base_url}/play-canned/playing_radio_99", timeout=2)

    assert resp.status_code == 404
    assert resp.json() == {"error": "unknown_canned_id", "id": "playing_radio_99"}
    assert plays == []
    assert not [
        t for t in threading.enumerate() if t.name.startswith("radiobox-canned-")
    ]
    warnings = [r for r in caplog.records if r.levelno >= logging.WARNING]
    assert warnings == [], [r.getMessage() for r in warnings]
