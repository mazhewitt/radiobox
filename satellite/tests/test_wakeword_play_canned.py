"""Tests for the satellite's loopback /play-canned/<id> endpoint."""
from __future__ import annotations

import threading
import time
from unittest import mock

import pytest
import requests

import wakeword
from wakeword import Config


@pytest.fixture
def base_config():
    return Config(
        enabled=True,
        input_mode="alsa",
        capture_device="default",
        fixture_path=None,
        model_name="hey_jarvis",
        confidence=0.5,
        capture_ms=4000,
        orchestrator_url="http://127.0.0.1:9999",
        request_timeout_s=30,
        listening_start_timeout_s=0.5,
    )


@pytest.fixture
def fake_canned_lookup(tmp_path, monkeypatch):
    """Stand up a fake canned-by-id lookup with two known phrase ids."""
    canned_dir = tmp_path / "canned"
    canned_dir.mkdir()
    radio4 = canned_dir / "playing_radio_4.wav"
    radio4.write_bytes(b"RIFF" + b"\x00" * 40)
    stopped = canned_dir / "stopped.wav"
    stopped.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(
        wakeword,
        "_CANNED_BY_ID",
        {"playing_radio_4": radio4, "stopped": stopped},
    )
    return {"playing_radio_4": radio4, "stopped": stopped}


def _start_server(base_config, port):
    t = threading.Thread(
        target=wakeword.run_health_server,
        args=(base_config,),
        kwargs={"port": port},
        daemon=True,
    )
    t.start()
    time.sleep(0.2)
    return t


# ---- Unit-level: play_canned_by_id ----


def test_play_canned_by_id_unknown_returns_false(fake_canned_lookup, monkeypatch):
    started: list = []
    monkeypatch.setattr(wakeword.threading.Thread, "start", lambda self: started.append(self))
    assert wakeword.play_canned_by_id("does_not_exist") is False
    assert started == []


def test_play_canned_by_id_known_spawns_thread(fake_canned_lookup, monkeypatch):
    started: list = []
    monkeypatch.setattr(wakeword.threading.Thread, "start", lambda self: started.append(self))
    assert wakeword.play_canned_by_id("playing_radio_4") is True
    assert len(started) == 1
    thread = started[0]
    assert thread.daemon is True
    assert thread._target is wakeword._play_wav_blocking
    assert thread._args == (fake_canned_lookup["playing_radio_4"],)


# ---- HTTP integration ----


def test_play_canned_known_id_returns_202(base_config, fake_canned_lookup, monkeypatch):
    """POST /play-canned/<known_id> dispatches and returns 202 immediately."""
    monkeypatch.setattr(wakeword, "_play_wav_blocking", lambda path: None)
    _start_server(base_config, 18101)

    resp = requests.post(
        "http://127.0.0.1:18101/play-canned/playing_radio_4", timeout=2
    )
    assert resp.status_code == 202
    body = resp.json()
    assert body == {"id": "playing_radio_4", "dispatched": True}


def test_play_canned_unknown_id_returns_404(base_config, fake_canned_lookup):
    """POST /play-canned/<unknown_id> returns 404 with a structured body."""
    _start_server(base_config, 18102)

    resp = requests.post(
        "http://127.0.0.1:18102/play-canned/playing_radio_99", timeout=2
    )
    assert resp.status_code == 404
    body = resp.json()
    assert body == {"error": "unknown_canned_id", "id": "playing_radio_99"}


def test_play_canned_empty_manifest_returns_503(base_config, monkeypatch):
    """Empty _CANNED_BY_ID (e.g. baked WAVs missing) returns 503."""
    monkeypatch.setattr(wakeword, "_CANNED_BY_ID", {})
    _start_server(base_config, 18103)

    resp = requests.post(
        "http://127.0.0.1:18103/play-canned/anything", timeout=2
    )
    assert resp.status_code == 503
    assert resp.json() == {"error": "manifest_empty"}


def test_play_canned_does_not_interrupt_in_flight_chime(
    base_config, fake_canned_lookup, monkeypatch
):
    """Concurrency contract: a /play-canned/<id> call dispatches on the
    canned-ack sink and does NOT touch the chime state machine. A registered
    chime process remains untouched."""
    monkeypatch.setattr(wakeword, "_play_wav_blocking", lambda path: None)
    _start_server(base_config, 18104)

    fake_chime_proc = mock.Mock()
    fake_chime_proc.poll.return_value = None  # still running
    with wakeword._chime_lock:
        wakeword._chime_process = fake_chime_proc
    try:
        resp = requests.post(
            "http://127.0.0.1:18104/play-canned/stopped", timeout=2
        )
        assert resp.status_code == 202
        # Chime process must NOT have been killed by the canned-ack dispatch.
        fake_chime_proc.kill.assert_not_called()
    finally:
        with wakeword._chime_lock:
            wakeword._chime_process = None
