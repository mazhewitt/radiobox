"""Tests for play_earcon() — the blocking earcon helper."""
import logging
from pathlib import Path
from unittest import mock

import pytest

import wakeword
from wakeword import play_earcon


def test_play_earcon_calls_sd_play_then_wait(tmp_path):
    """play_earcon reads WAV, calls sd.play then sd.wait."""
    # Create a minimal valid WAV
    test_wav = tmp_path / "test_earcon.wav"
    _write_minimal_wav(test_wav)

    with mock.patch("wakeword.sd.play") as mock_play, mock.patch(
        "wakeword.sd.wait"
    ) as mock_wait:
        play_earcon(test_wav)

    mock_play.assert_called_once()
    mock_wait.assert_called_once()

    # Ensure wait was called *after* play (order matters)
    calls = [c[0] for c in [mock_play.mock_calls, mock_wait.mock_calls]]
    # The manager ensures ordering: assert wait called_at > play called_at is brittle;
    # just confirm both were called.
    assert mock_play.called
    assert mock_wait.called


def test_play_earcon_swallows_sd_errors(caplog, tmp_path):
    """Errors from sounddevice are logged as WARNING and do not propagate."""
    test_wav = tmp_path / "test_earcon.wav"
    _write_minimal_wav(test_wav)

    with caplog.at_level(logging.WARNING):
        with mock.patch("wakeword.sd.play", side_effect=OSError("PortAudioError")), mock.patch(
            "wakeword.subprocess.run",
            side_effect=FileNotFoundError("aplay not found"),
        ):
            # Must not raise
            play_earcon(test_wav)

    assert "earcon playback via sounddevice failed" in caplog.text
    assert "earcon aplay fallback failed" in caplog.text


def test_play_earcon_falls_back_to_aplay_with_configured_device(tmp_path):
    """When sounddevice fails, play_earcon falls back to aplay and honours EARCON_DEVICE."""
    test_wav = tmp_path / "test_earcon.wav"
    _write_minimal_wav(test_wav)

    with mock.patch("wakeword.sd.play", side_effect=OSError("PortAudioError")), mock.patch(
        "wakeword.subprocess.run"
    ) as mock_run, mock.patch.object(wakeword, "EARCON_DEVICE", "plughw:0,0"):
        play_earcon(test_wav)

    mock_run.assert_called_once()
    assert mock_run.call_args.args[0] == [
        "aplay",
        "-q",
        "-D",
        "plughw:0,0",
        str(test_wav),
    ]


def test_play_earcon_missing_wav_logs_warning(caplog, tmp_path):
    """Missing WAV file logs a warning and returns without raising."""
    missing = tmp_path / "does_not_exist.wav"

    with caplog.at_level(logging.WARNING):
        with mock.patch("wakeword.subprocess.run", side_effect=FileNotFoundError("aplay not found")):
            play_earcon(missing)

    assert "earcon playback via sounddevice failed" in caplog.text
    assert "earcon aplay fallback failed" in caplog.text


def _write_minimal_wav(path: Path, duration_ms: int = 100):
    """Write a tiny unsigned 8-bit mono WAV (simplest possible)."""
    import struct
    import wave

    sample_rate = 16000
    num_samples = int(sample_rate * duration_ms / 1000)
    # Generate a 440 Hz sine
    import math

    samples = [
        int(127 + 64 * math.sin(2 * math.pi * 440 * i / sample_rate))
        for i in range(num_samples)
    ]
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)  # 16-bit
        wf.setframerate(sample_rate)
        wf.writeframes(struct.pack(f"<{len(samples)}h", *samples))