"""Tests for the timer-chime endpoints (voice-timers §4.2/4.3).

The actual ``aplay`` invocation is patched out — we only verify the
satellite-side state machine, the path-traversal guard, the auto-silence
timeout, and that ``stop_chime`` interrupts an in-flight playback.
"""
from __future__ import annotations

import json
import threading
import time
from pathlib import Path
from unittest import mock

import pytest
import requests

import chime
import chime_control
import config
import http_server
import wakeword
from config import Config


@pytest.fixture
def base_config(tmp_path):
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
def chime_dir(tmp_path, monkeypatch):
    """Stand up a chime dir with a single fake WAV file."""
    d = tmp_path / "chimes"
    d.mkdir()
    (d / "timer-fire.wav").write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(chime, "CHIME_DIR", d)
    monkeypatch.setattr(chime, "CHIME_DEVICE", None)  # no -D flag in tests
    monkeypatch.setattr(chime, "CHIME_AUTO_SILENCE_S", 60)
    return d


def test_resolve_chime_path_returns_path_when_present(chime_dir):
    p = chime._resolve_chime_path("timer-fire.wav")
    assert p == chime_dir / "timer-fire.wav"


def test_resolve_chime_path_rejects_path_traversal(chime_dir):
    assert chime._resolve_chime_path("../etc/passwd") is None
    assert chime._resolve_chime_path("subdir/foo.wav") is None
    assert chime._resolve_chime_path(".hidden.wav") is None


def test_resolve_chime_path_returns_none_for_missing(chime_dir):
    assert chime._resolve_chime_path("does-not-exist.wav") is None


def test_play_chime_blocking_returns_completed_on_clean_exit(chime_dir):
    """When aplay exits 0, completed=True, interrupted=False."""
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = 0
    fake_proc.wait.return_value = 0
    fake_proc.returncode = 0

    with mock.patch.object(wakeword.subprocess, "Popen", return_value=fake_proc):
        result = chime_control.play_chime_blocking("timer-fire.wav")

    assert result["completed"] is True
    assert result["interrupted"] is False
    assert "auto_silenced" not in result or result["auto_silenced"] is False


def test_play_chime_blocking_marks_interrupted_on_negative_returncode(chime_dir):
    """aplay killed by SIGKILL/SIGTERM -> negative returncode -> interrupted."""
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = -9
    fake_proc.wait.return_value = -9
    fake_proc.returncode = -9

    with mock.patch.object(wakeword.subprocess, "Popen", return_value=fake_proc):
        result = chime_control.play_chime_blocking("timer-fire.wav")

    assert result["interrupted"] is True
    assert result["completed"] is False


def test_play_chime_blocking_returns_error_on_missing_wav(chime_dir):
    """Unknown filename returns a structured error, no aplay call attempted."""
    with mock.patch.object(wakeword.subprocess, "Popen") as popen:
        result = chime_control.play_chime_blocking("nope.wav")
    assert result["error"] == "chime_wav_not_found"
    popen.assert_not_called()


def test_play_chime_blocking_auto_silences_on_timeout(chime_dir, monkeypatch):
    """If aplay runs longer than CHIME_AUTO_SILENCE_S, kill it and mark
    auto_silenced=True."""
    monkeypatch.setattr(chime, "CHIME_AUTO_SILENCE_S", 1)
    fake_proc = mock.Mock()
    # First wait raises TimeoutExpired; second wait (after kill) returns.
    fake_proc.wait.side_effect = [
        wakeword.subprocess.TimeoutExpired(cmd="aplay", timeout=1),
        -9,
    ]
    fake_proc.poll.return_value = -9
    fake_proc.returncode = -9
    fake_proc.kill = mock.Mock()

    with mock.patch.object(wakeword.subprocess, "Popen", return_value=fake_proc):
        result = chime_control.play_chime_blocking("timer-fire.wav")

    fake_proc.kill.assert_called_once()
    assert result["auto_silenced"] is True
    assert result["completed"] is False


def test_stop_chime_kills_running_process(chime_dir):
    """If a chime is currently registered as running, stop_chime kills it."""
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = None  # still running
    with chime._chime_lock:
        chime._chime_process = fake_proc
    try:
        assert chime_control.stop_chime() is True
        fake_proc.kill.assert_called_once()
    finally:
        with chime._chime_lock:
            chime._chime_process = None


def test_stop_chime_returns_false_when_idle(chime_dir):
    with chime._chime_lock:
        chime._chime_process = None
    assert chime_control.stop_chime() is False


# ---- HTTP server integration ----


def _start_server(base_config, port):
    t = threading.Thread(
        target=http_server.run_health_server,
        args=(base_config,),
        kwargs={"port": port},
        daemon=True,
    )
    t.start()
    time.sleep(0.2)
    return t


def test_chime_start_endpoint_invokes_play_with_wav_file(base_config, chime_dir):
    """POST /chime/start { wav_file } -> 200 with the play_chime_blocking result."""
    _start_server(base_config, 18091)
    captured = {}

    def fake_play(wav_file):
        captured["wav"] = wav_file
        return {"completed": True, "interrupted": False, "played_ms": 42}

    with mock.patch.object(chime_control, "play_chime_blocking", side_effect=fake_play):
        resp = requests.post(
            "http://127.0.0.1:18091/chime/start",
            json={"wav_file": "timer-fire.wav"},
            timeout=2,
        )

    assert resp.status_code == 200
    assert captured["wav"] == "timer-fire.wav"
    body = resp.json()
    assert body["completed"] is True
    assert body["played_ms"] == 42


def test_chime_start_endpoint_400_on_missing_wav_file(base_config, chime_dir):
    _start_server(base_config, 18092)
    resp = requests.post(
        "http://127.0.0.1:18092/chime/start", json={}, timeout=2
    )
    assert resp.status_code == 400
    assert resp.json()["error"] == "missing_wav_file"


def test_chime_stop_endpoint_returns_stopped_flag(base_config, chime_dir):
    """POST /chime/stop returns { stopped: bool } reflecting stop_chime()."""
    _start_server(base_config, 18093)
    with mock.patch.object(chime_control, "stop_chime", return_value=True):
        resp = requests.post("http://127.0.0.1:18093/chime/stop", timeout=2)
    assert resp.status_code == 200
    assert resp.json()["stopped"] is True


def test_health_still_works_alongside_chime(base_config, chime_dir):
    """Adding chime endpoints must not break the existing /health endpoint."""
    _start_server(base_config, 18094)
    resp = requests.get("http://127.0.0.1:18094/health", timeout=2)
    assert resp.status_code == 200
    assert resp.json()["running"] is True
