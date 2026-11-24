"""voice-timers: a chime nobody acknowledges is stopped by the satellite after
60 seconds (the auto-silence cap), and the reply tells the orchestrator so.

The orchestrator half (restore + fired timer gone) is proven in
crates/radiobox-orchestrator/tests/voice_timers_cancel_no_timer_and_chime_auto_silence.rs.
"""
from __future__ import annotations

import importlib
import subprocess
from pathlib import Path

import chime
import chime_control


class _NeverEndingChime:
    """A pw-play process that would ring forever: `wait(timeout=...)` expires."""

    def __init__(self):
        self.wait_timeouts = []
        self.killed = False
        self.returncode = None

    def wait(self, timeout=None):
        self.wait_timeouts.append(timeout)
        if timeout is not None and not self.killed:
            raise subprocess.TimeoutExpired("pw-play", timeout)
        self.returncode = -9 if self.killed else 0
        return self.returncode

    def kill(self):
        self.killed = True

    def poll(self):
        return self.returncode


# spec: voice-timers/chime-auto-silences-after-60-seconds
def test_auto_silence_cap_defaults_to_60_seconds(monkeypatch):
    monkeypatch.delenv("RADIOBOX_CHIME_AUTO_SILENCE_S", raising=False)
    try:
        assert importlib.reload(chime).CHIME_AUTO_SILENCE_S == 60
    finally:
        importlib.reload(chime)


# spec: voice-timers/chime-auto-silences-after-60-seconds
def test_unacknowledged_chime_is_stopped_at_the_auto_silence_cap(monkeypatch, tmp_path):
    proc = _NeverEndingChime()
    monkeypatch.setattr(chime_control.subprocess, "Popen", lambda *a, **k: proc)
    monkeypatch.setattr(chime, "CHIME_AUTO_SILENCE_S", 60)
    monkeypatch.setattr(chime, "_chime_process", None)
    wav = tmp_path / "chime.wav"
    wav.write_bytes(b"RIFF")

    result = chime_control._play_chime_via_pwplay(Path(wav))

    assert proc.wait_timeouts[0] == 60, "playback is waited on for at most 60 s"
    assert proc.killed, "the satellite stops the chime at the cap"
    assert result["auto_silenced"] is True
    assert result["completed"] is False
    assert chime._chime_process is None, "no chime left ringing"
