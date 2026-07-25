"""Tests for the §3.3 PipeWire producer cutover in the satellite.

When RADIOBOX_AUDIO_OUT=pipewire (PIPEWIRE_MODE), every voice-feedback cue
plays via `pw-play --media-role=Notification` so the WirePlumber always-kitchen
rule pins it to the kitchen sink. The legacy ALSA/sounddevice paths are skipped
entirely. These tests patch the subprocess layer and assert the pw-play argv.
"""
from __future__ import annotations

from pathlib import Path
from unittest import mock

import pytest

import audio_playback
import chime
import chime_control
import wakeword


@pytest.fixture
def pipewire_mode(monkeypatch):
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", True)


@pytest.fixture
def chime_dir(tmp_path, monkeypatch):
    d = tmp_path / "chimes"
    d.mkdir()
    (d / "timer-fire.wav").write_bytes(b"RIFF" + b"\x00" * 40)
    monkeypatch.setattr(chime, "CHIME_DIR", d)
    monkeypatch.setattr(chime, "CHIME_AUTO_SILENCE_S", 60)
    return d


def test_pwplay_command_tags_notification_role():
    cmd = audio_playback._pwplay_command(Path("/tmp/x.wav"))
    assert cmd[0] == "pw-play"
    assert "--media-role=Notification" in cmd
    assert cmd[-1] == "/tmp/x.wav"
    # No volume flag unless requested.
    assert not any(a.startswith("--volume") for a in cmd)
    cmd_v = audio_playback._pwplay_command(Path("/tmp/x.wav"), volume=0.3)
    assert "--volume=0.3" in cmd_v


def test_play_wav_blocking_uses_pwplay_in_pipewire_mode(pipewire_mode, tmp_path):
    wav = tmp_path / "ack.wav"
    wav.write_bytes(b"RIFF" + b"\x00" * 40)
    with mock.patch.object(audio_playback.subprocess, "run") as run:
        run.return_value = mock.Mock(returncode=0)
        audio_playback._play_wav_blocking(wav)
    run.assert_called_once()
    argv = run.call_args.args[0]
    assert argv[0] == "pw-play"
    assert "--media-role=Notification" in argv
    assert argv[-1] == str(wav)


def test_play_wav_blocking_pipewire_does_not_touch_sounddevice(pipewire_mode, tmp_path):
    """The pw-play path must not fall through to sd.play (the card is owned by
    the engine; sounddevice can't open it)."""
    wav = tmp_path / "ack.wav"
    wav.write_bytes(b"RIFF" + b"\x00" * 40)
    with mock.patch.object(audio_playback.subprocess, "run", return_value=mock.Mock(returncode=0)), \
         mock.patch.object(audio_playback.sd, "play") as sd_play:
        audio_playback._play_wav_blocking(wav)
    sd_play.assert_not_called()


def test_play_chime_blocking_uses_pwplay_in_pipewire_mode(pipewire_mode, chime_dir):
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = 0
    fake_proc.wait.return_value = 0
    fake_proc.returncode = 0
    with mock.patch.object(audio_playback.subprocess, "Popen", return_value=fake_proc) as popen:
        result = chime_control.play_chime_blocking("timer-fire.wav")
    argv = popen.call_args.args[0]
    assert argv[0] == "pw-play"
    assert "--media-role=Notification" in argv
    assert result["completed"] is True
    assert result["interrupted"] is False


def test_pipewire_chime_is_killable_via_stop(pipewire_mode, chime_dir):
    """A running pw-play chime is interruptible through the shared
    _chime_process slot, so stop_chime() kills it like the aplay backend."""
    import threading

    proc = mock.Mock()
    proc.poll.return_value = None  # still running

    block = threading.Event()

    def fake_wait(timeout=None):
        # Simulate a long-running chime until stop_chime kills it.
        if not block.wait(timeout=0.2):
            raise chime_control.subprocess.TimeoutExpired(cmd="pw-play", timeout=timeout)
        return -9

    proc.wait.side_effect = fake_wait
    proc.returncode = -9

    with mock.patch.object(audio_playback.subprocess, "Popen", return_value=proc):
        t = threading.Thread(target=chime_control.play_chime_blocking, args=("timer-fire.wav",))
        t.start()
        # Give the chime thread a moment to register _chime_process.
        import time
        time.sleep(0.05)
        stopped = chime_control.stop_chime()
        block.set()
        t.join(timeout=2)

    assert stopped is True
    proc.kill.assert_called()
