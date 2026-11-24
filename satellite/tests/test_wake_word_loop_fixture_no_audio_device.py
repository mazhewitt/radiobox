"""wake-word-loop: fixture mode runs cleanly on a guest with no /dev/snd.

The fixture loop is driven end to end with every playback backend failing the
way it does on a host with no sound device: sounddevice raises (PortAudio has
no output device) and `aplay` is not there. The run must finish, dispatch the
fixture WAV, and both the speech-end tick and the deferred ack must fail
quietly -- a WARN, no exception escaping any thread.
"""
from __future__ import annotations

import logging
import threading
import time
import wave
from pathlib import Path

import numpy as np
import pytest

import ack
import audio_playback
import canned
import detect_loop
import dispatch
from tests.conftest import FakeWakeModel, build_cfg

REPO_ROOT = Path(__file__).resolve().parents[2]
RADIO4_WAV = REPO_ROOT / "sounds" / "wake-play-radio4.wav"

_SD_FAILED = "canned-ack playback via sounddevice failed"
_APLAY_FAILED = "canned-ack aplay (default) fallback failed"


class _NoOutputDevice(Exception):
    """What PortAudio raises when the host has no output device."""


class _FakeResp:
    status_code = 200
    text = ""

    def json(self):
        return {}


def _write_wav(path: Path) -> Path:
    with wave.open(str(path), "wb") as wf:
        wf.setnchannels(1)
        wf.setsampwidth(2)
        wf.setframerate(16000)
        wf.writeframes(np.zeros(1600, dtype=np.int16).tobytes())
    return path


def _wait_for(condition, *, timeout_s: float = 20.0) -> bool:
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if condition():
            return True
        time.sleep(0.01)
    return condition()


# spec: wake-word-loop/fixture-mode-starts-cleanly-on-a-guest-with-no-dev-snd
def test_fixture_run_with_no_sound_device_completes_and_cues_fail_silently(
    monkeypatch, tmp_path, caplog
):
    if not RADIO4_WAV.exists():
        pytest.skip(f"fixture missing: {RADIO4_WAV}")

    # A host with no /dev/snd: no output device for sounddevice, no aplay.
    def no_device(*args, **kwargs):
        raise _NoOutputDevice("Error querying device -1")

    def no_aplay(command, *args, **kwargs):
        raise FileNotFoundError(2, "No such file or directory", command[0])

    monkeypatch.setattr(audio_playback.sd, "play", no_device)
    monkeypatch.setattr(audio_playback.sd, "query_devices", no_device)
    monkeypatch.setattr(audio_playback.subprocess, "run", no_aplay)
    monkeypatch.setattr(audio_playback.subprocess, "Popen", no_aplay)
    monkeypatch.setattr(audio_playback, "ACK_DEVICE", None)
    monkeypatch.setattr(audio_playback, "PIPEWIRE_MODE", False)

    tick_wav = _write_wav(tmp_path / "tick.wav")
    ack_wav = _write_wav(tmp_path / "ack-1.wav")
    monkeypatch.setattr(canned, "_CANNED_BY_ID", {"tick": tick_wav})
    monkeypatch.setattr(canned, "_ACK_PATHS", [ack_wav])

    thread_errors: list = []
    monkeypatch.setattr(threading, "excepthook", lambda args: thread_errors.append(args))

    def ack_fired() -> bool:
        return any("ack.fired_deferred" in r.getMessage() for r in caplog.records)

    listen_posts: list = []

    def fake_post(url, files=None, headers=None, timeout=None, **kwargs):
        if url.endswith("/listen"):
            listen_posts.append(files)
            # Hold the reply until the deferred-ack timer has fired, so the
            # ack's own playback attempt is part of the run under test.
            _wait_for(ack_fired)
        return _FakeResp()

    monkeypatch.setattr(dispatch.requests, "post", fake_post)
    monkeypatch.setattr(detect_loop, "Model", lambda **kwargs: FakeWakeModel())

    cfg = build_cfg(
        input_mode="fixture",
        fixture_path=RADIO4_WAV,
        capture_ms=4000,
        vad_no_speech_ms=200,
        tick_enabled=True,
        ack_grace_ms=1,
    )

    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        detect_loop.run_loop(cfg)

        # Both cue threads (tick, ack) end in the final aplay fallback WARN.
        assert _wait_for(
            lambda: sum(_APLAY_FAILED in r.getMessage() for r in caplog.records) >= 2
        ), [r.getMessage() for r in caplog.records]

    messages = [r.getMessage() for r in caplog.records]
    assert len(listen_posts) == 1, "the fixture WAV is dispatched to /listen"
    fields = {name: part[1] for name, part in listen_posts[0] if part[0] is None}
    assert fields["source"] == "wakeword"
    assert ack_fired(), "the deferred ack is scheduled and its timer fires"
    sd_failures = [r for r in caplog.records if _SD_FAILED in r.getMessage()]
    assert len(sd_failures) >= 2, messages
    assert all(r.levelno == logging.WARNING for r in sd_failures)
    assert not any("ack.fire_failed" in m for m in messages), (
        "ack playback failure is swallowed inside the player, not escaped"
    )
    assert not any("playback_failed" in m for m in messages), (
        "tick playback failure is swallowed inside the player, not escaped"
    )
    assert thread_errors == [], "no cue thread died with an exception"
