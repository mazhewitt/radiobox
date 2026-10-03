"""wake-warmup-boop-race/03: the warm-up reaper logs how each poke ended
(real subprocesses via `sh -c`, never a mocked Popen)."""
from __future__ import annotations

import logging
import threading
import time

import pytest

import audio_playback
import canned
import warmup
from tests.test_wakeword_warmup import _cfg


@pytest.fixture
def poke(monkeypatch, tmp_path):
    asset = tmp_path / "warmup.wav"
    asset.write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)
    monkeypatch.setitem(canned._CANNED_BY_ID, "warmup", asset)
    scripts: list[str] = []
    monkeypatch.setattr(
        audio_playback, "_pwplay_command", lambda _p: ["sh", "-c", scripts.pop(0)]
    )
    procs = []
    real_popen = warmup.subprocess.Popen

    def popen(*a, **k):
        p = real_popen(*a, **k)
        procs.append(p)
        return p

    monkeypatch.setattr(warmup.subprocess, "Popen", popen)
    yield scripts, procs
    for p in procs:
        if p.poll() is None:
            p.kill()
    _join_reapers()


def _join_reapers(timeout=10.0):
    for t in threading.enumerate():
        if t.name == "radiobox-warmup-reap":
            t.join(timeout)
            assert not t.is_alive(), "reaper did not finish"


def _msgs(caplog, level=None):
    return [
        r.getMessage()
        for r in caplog.records
        if r.name == "radiobox.wakeword" and (level is None or r.levelno == level)
    ]


def test_natural_end_logs_ended_at_info(poke, caplog):
    scripts, _ = poke
    scripts.append("exit 0")
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        _join_reapers()
    infos = _msgs(caplog, logging.INFO)
    assert any(m.startswith("warmup.ended rc=0 dur_ms=") for m in infos), infos
    assert _msgs(caplog, logging.WARNING) == []
    assert warmup._warmup_process is None and warmup._warmup_started_ns is None


def test_nonzero_rc_logs_failed_with_stderr(poke, caplog):
    scripts, _ = poke
    scripts.append("echo 'pw-play: Host is down' >&2; exit 1")
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        _join_reapers()
    warns = [m for m in _msgs(caplog, logging.WARNING) if m.startswith("warmup.failed")]
    assert len(warns) == 1, warns
    assert warns[0].startswith("warmup.failed rc=1 stderr=")
    assert "Host is down" in warns[0]
    assert warmup._warmup_process is None


def test_failed_stderr_is_tail_truncated(poke, caplog):
    scripts, _ = poke
    scripts.append("printf 'HEADMARK%.0s' $(seq 1 100) >&2; printf 'TAILMARK' >&2; exit 3")
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        _join_reapers()
    (msg,) = [m for m in _msgs(caplog, logging.WARNING) if m.startswith("warmup.failed")]
    assert msg.startswith("warmup.failed rc=3 stderr=")
    tail = msg[len("warmup.failed rc=3 stderr="):]
    assert tail.endswith("TAILMARK")
    assert len(tail) <= 310, len(tail)


def test_ended_with_multiline_stderr_logs_flattened_tail(poke, caplog):
    scripts, _ = poke
    scripts.append("printf 'line one\\nline two\\n' >&2; exit 0")
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        _join_reapers()
    (msg,) = [m for m in _msgs(caplog, logging.INFO) if m.startswith("warmup.ended")]
    assert msg.startswith("warmup.ended rc=0 dur_ms=")
    assert msg.endswith(" stderr=line one | line two"), msg
    assert "\n" not in msg


def test_ended_with_empty_stderr_is_unchanged(poke, caplog):
    import re
    scripts, _ = poke
    scripts.append("exit 0")
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        _join_reapers()
    (msg,) = [m for m in _msgs(caplog, logging.INFO) if m.startswith("warmup.ended")]
    assert re.fullmatch(r"warmup\.ended rc=0 dur_ms=\d+", msg), msg


def test_failed_multiline_stderr_is_one_line(poke, caplog):
    scripts, _ = poke
    scripts.append("printf 'first\\nsecond\\n' >&2; exit 2")
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        _join_reapers()
    (msg,) = [m for m in _msgs(caplog, logging.WARNING) if m.startswith("warmup.failed")]
    assert msg == "warmup.failed rc=2 stderr=first | second", msg


def test_superseded_kill_is_not_a_failure_and_keeps_clock(poke, caplog):
    scripts, procs = poke
    scripts += ["exec sleep 5", "exec sleep 5"]
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        started = warmup._warmup_started_ns
        warmup.start_warmup(_cfg())
        assert warmup._warmup_started_ns == started, "supersede must keep the clock"
        procs[0].wait(5)
        # wait until first reaper logged
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline and not any(
            m.startswith("warmup.superseded") for m in _msgs(caplog)
        ):
            time.sleep(0.01)
        assert any(m.startswith("warmup.superseded") for m in _msgs(caplog))
        assert not any(m.startswith("warmup.failed") for m in _msgs(caplog))
        assert warmup._warmup_process is procs[1], "identity guard holds"
        assert warmup._warmup_started_ns == started
        warmup.stop_warmup()
        _join_reapers()
    assert not any(m.startswith("warmup.failed") for m in _msgs(caplog))


def test_stop_warmup_kill_is_not_a_failure(poke, caplog):
    scripts, _ = poke
    scripts.append("exec sleep 5")
    with caplog.at_level(logging.DEBUG, logger="radiobox.wakeword"):
        warmup.start_warmup(_cfg())
        assert warmup.stop_warmup() is True
        _join_reapers()
    assert any(m.startswith("warmup.superseded") for m in _msgs(caplog))
    assert not any(m.startswith("warmup.failed") for m in _msgs(caplog))
    assert warmup._warmup_process is None
