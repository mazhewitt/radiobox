"""Kill-on-supersede for in-flight RESULT (canned-ack) playback.

reify-conversation-entity task 3.4: a superseding wake (which advances the
mirrored active epoch) must stop a stale turn's answer that is still playing,
generalising the chime's handle-tracked kill to result audio. Cue playback
(boop/tick/ack) is NOT tracked and must never be killed by a supersede.
"""
from __future__ import annotations

from pathlib import Path
from unittest import mock

import pytest

import audio_playback


@pytest.fixture(autouse=True)
def _reset_result_state():
    """The epoch + result-playback handles are module globals; reset around
    every test so cases can't pollute each other."""
    def _clear():
        with audio_playback._epoch_lock:
            audio_playback._active_epoch = 0
        with audio_playback._result_lock:
            audio_playback._result_process = None
            audio_playback._result_sd_active = False

    _clear()
    yield
    _clear()


# ---- stop_result_playback ----


def test_stop_result_playback_kills_tracked_process():
    proc = mock.Mock()
    proc.poll.return_value = None  # still running
    with audio_playback._result_lock:
        audio_playback._result_process = proc
    assert audio_playback.stop_result_playback() is True
    proc.kill.assert_called_once()
    assert audio_playback._result_process is None


def test_stop_result_playback_noop_when_idle():
    assert audio_playback.stop_result_playback() is False


def test_stop_result_playback_stops_sounddevice(monkeypatch):
    fake_sd = mock.Mock()
    monkeypatch.setattr(audio_playback, "sd", fake_sd)
    with audio_playback._result_lock:
        audio_playback._result_sd_active = True
    assert audio_playback.stop_result_playback() is True
    fake_sd.stop.assert_called_once()
    assert audio_playback._result_sd_active is False


def test_stop_result_playback_leaves_finished_process_alone():
    proc = mock.Mock()
    proc.poll.return_value = 0  # already exited
    with audio_playback._result_lock:
        audio_playback._result_process = proc
    # Nothing to interrupt; an already-exited proc must not be "killed".
    assert audio_playback.stop_result_playback() is False
    proc.kill.assert_not_called()


# ---- set_active_epoch supersede trigger ----


def test_advancing_epoch_stops_in_flight_result(monkeypatch):
    called = []
    monkeypatch.setattr(audio_playback, "stop_result_playback", lambda: called.append(True))
    audio_playback.set_active_epoch(1)  # 0 -> 1
    audio_playback.set_active_epoch(2)  # 1 -> 2
    assert len(called) == 2, "each advance supersedes the prior turn's result"


def test_non_advancing_epoch_does_not_stop_result(monkeypatch):
    audio_playback.set_active_epoch(5)  # establish 5 (real stop is a harmless no-op)
    called = []
    monkeypatch.setattr(audio_playback, "stop_result_playback", lambda: called.append(True))
    audio_playback.set_active_epoch(5)  # equal — not an advance
    audio_playback.set_active_epoch(3)  # older — not an advance
    assert called == [], "only a strictly newer epoch supersedes"


# ---- _run_playback_command tracking semantics ----


def test_tracked_command_registers_and_supersede_raises(monkeypatch):
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = None
    fake_proc.wait.return_value = None
    fake_proc.returncode = -9  # SIGKILL — superseded
    monkeypatch.setattr(audio_playback.subprocess, "Popen", lambda *a, **k: fake_proc)
    with pytest.raises(audio_playback._ResultSuperseded):
        audio_playback._run_playback_command(["aplay", "x.wav"], track_result=True)


def test_tracked_command_kills_prior_result(monkeypatch):
    prior = mock.Mock()
    prior.poll.return_value = None  # still running
    with audio_playback._result_lock:
        audio_playback._result_process = prior
    new_proc = mock.Mock()
    new_proc.poll.return_value = None
    new_proc.wait.return_value = None
    new_proc.returncode = 0
    monkeypatch.setattr(audio_playback.subprocess, "Popen", lambda *a, **k: new_proc)
    audio_playback._run_playback_command(["aplay", "x.wav"], track_result=True)
    prior.kill.assert_called_once()
    # The slot is cleared once the (completed) playback returns.
    assert audio_playback._result_process is None


def test_tracked_command_nonzero_exit_falls_through(monkeypatch):
    fake_proc = mock.Mock()
    fake_proc.poll.return_value = None
    fake_proc.wait.return_value = None
    fake_proc.returncode = 1  # genuine failure — caller falls through to next backend
    monkeypatch.setattr(audio_playback.subprocess, "Popen", lambda *a, **k: fake_proc)
    with pytest.raises(audio_playback.subprocess.CalledProcessError):
        audio_playback._run_playback_command(["aplay", "x.wav"], track_result=True)


def test_untracked_command_uses_subprocess_run(monkeypatch):
    ran = []
    monkeypatch.setattr(audio_playback.subprocess, "run", lambda *a, **k: ran.append(a))
    popen_called = []
    monkeypatch.setattr(
        audio_playback.subprocess, "Popen", lambda *a, **k: popen_called.append(a)
    )
    audio_playback._run_playback_command(["aplay", "x.wav"], track_result=False)
    assert len(ran) == 1, "cue playback uses subprocess.run, unchanged"
    assert popen_called == [], "cue playback never registers a killable handle"


# ---- pre-play gate + ladder-halt (close the gate→spawn→play race) ----


def test_pre_play_gate_skips_superseded_result(monkeypatch):
    """A result whose epoch is older than the active epoch at PLAY time is
    skipped before any backend emits audio (the handler gate may have passed,
    then a wake superseded it between gate and playback)."""
    audio_playback.set_active_epoch(2)
    ran = []
    monkeypatch.setattr(audio_playback, "_run_playback_command", lambda *a, **k: ran.append(a))
    fake_sd = mock.Mock()
    monkeypatch.setattr(audio_playback, "sd", fake_sd)

    # request_epoch 1 < active 2 → superseded, must not play on any backend.
    audio_playback._play_wav_blocking(Path("/x.wav"), track_result=True, request_epoch=1)

    assert ran == [], "no subprocess backend runs for a superseded result"
    fake_sd.play.assert_not_called()


def test_sd_supersede_does_not_fall_through_to_aplay(monkeypatch):
    """If the sounddevice result is stopped mid-playback by a supersede, the
    fallback aplay backend must NOT run (which would replay the stale result).
    """
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", False)
    monkeypatch.setattr(audio_playback, "ACK_DEVICE", None)
    audio_playback.set_active_epoch(0)  # request_epoch 0 → pre-play gate is a no-op

    fake_wf = mock.MagicMock()
    inner = fake_wf.__enter__.return_value
    inner.readframes.return_value = b"\x00\x00"
    inner.getnframes.return_value = 1
    inner.getframerate.return_value = 16000
    monkeypatch.setattr(audio_playback.wave, "open", lambda *a, **k: fake_wf)
    monkeypatch.setattr(audio_playback, "_device_default_samplerate", lambda: 16000)

    fake_sd = mock.Mock()

    def fake_play(arr, samplerate):
        # Simulate a concurrent stop_result_playback() clearing the flag.
        with audio_playback._result_lock:
            audio_playback._result_sd_active = False

    fake_sd.play.side_effect = fake_play
    monkeypatch.setattr(audio_playback, "sd", fake_sd)

    fell_through = []
    monkeypatch.setattr(
        audio_playback, "_run_playback_command", lambda *a, **k: fell_through.append(a)
    )

    audio_playback._play_wav_blocking(Path("/x.wav"), track_result=True, request_epoch=0)

    fake_sd.play.assert_called_once()
    assert fell_through == [], "superseded sd playback must not fall through to aplay"
