"""Enacted path for deferred-ack-then-silence/01: the satellite retracts a
deferred ack the turn did not keep (plays "I didn't catch that")."""
from __future__ import annotations

import logging
import threading
import time
from pathlib import Path

import pytest

import ack
import audio_playback
import canned
import dispatch
from tests.conftest import build_cfg

SILENT_NO_ROUTE = {"ok": False, "tool": None, "result": {"state": "no_speech"}, "error": None}


class _Resp:
    status_code = 200
    text = ""

    def __init__(self, body):
        self._body = body

    def json(self):
        return self._body


class _Timeline:
    """Records cue/ack playback order. ``ack_play_s`` makes the ack take real
    time so a cue started mid-ack shows up as an overlap."""

    def __init__(self):
        self.events: list[str] = []
        self.ack_play_s = 0.0
        self.during_ack = None  # optional hook run halfway through the ack
        self._lock = threading.Lock()

    def add(self, event):
        with self._lock:
            self.events.append(event)

    def play_ack(self, path):
        self.add("ack_start")
        time.sleep(self.ack_play_s / 2)
        if self.during_ack is not None:
            self.during_ack()
        time.sleep(self.ack_play_s / 2)
        self.add("ack_end")

    @property
    def cues(self):
        return [e for e in self.events if e == "didnt"]


@pytest.fixture
def harness(monkeypatch):
    tl = _Timeline()
    monkeypatch.setattr(canned, "play_didnt_catch_that", lambda: tl.add("didnt"))
    monkeypatch.setattr(canned, "_ACK_PATHS", [Path("ack.wav")])
    monkeypatch.setattr(canned, "_select_ack_path", lambda: Path("ack.wav"))
    monkeypatch.setattr(audio_playback, "_play_wav_blocking", tl.play_ack)
    audio_playback.set_active_epoch(1)
    yield tl
    ack.cancel_pending_ack("test")


def _reply(monkeypatch, body):
    monkeypatch.setattr(dispatch.requests, "post", lambda *a, **k: _Resp(body))


def _fire_ack(turn_id, tl):
    ack.schedule_deferred_ack(1, turn_id=turn_id)
    deadline = time.monotonic() + 2
    while "ack_start" not in tl.events and time.monotonic() < deadline:
        time.sleep(0.005)
    assert "ack_start" in tl.events


def _wait_ack_done(tl):
    deadline = time.monotonic() + 2
    while "ack_end" not in tl.events and time.monotonic() < deadline:
        time.sleep(0.005)


def _run(turn_id, epoch=1, **cfg):
    dispatch._dispatch_and_arm(
        build_cfg(**cfg), b"RIFF", confidence=0.5, turn_id=turn_id, epoch=epoch
    )


def test_ack_fired_then_silent_no_route_retracts(harness, monkeypatch, caplog):
    _reply(monkeypatch, SILENT_NO_ROUTE)
    _fire_ack("T1", harness)
    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        _run("T1")
    assert harness.cues == ["didnt"]
    assert "ack.retracted turn_id=T1" in caplog.text


def test_ack_not_fired_stays_silent(harness, monkeypatch):
    _reply(monkeypatch, SILENT_NO_ROUTE)
    _run("T1")
    assert harness.events == []


def test_reply_with_tts_no_retraction(harness, monkeypatch):
    body = {"ok": False, "tool": None, "result": {"state": "no_speech", "tts": {"text": "x"}}}
    _reply(monkeypatch, body)
    _fire_ack("T1", harness)
    _run("T1")
    assert harness.cues == []


def test_reply_arming_follow_up_no_retraction(harness, monkeypatch):
    body = {"ok": False, "tool": None, "result": {"state": "no_speech", "expecting_reprompt": True}}
    _reply(monkeypatch, body)
    _fire_ack("T1", harness)
    _run("T1")
    assert harness.cues == []


def test_newer_wake_supersedes(harness, monkeypatch):
    _reply(monkeypatch, SILENT_NO_ROUTE)
    _fire_ack("T1", harness)
    audio_playback.set_active_epoch(2)
    _run("T1", epoch=1)
    assert harness.cues == []


def test_previous_turns_ack_does_not_leak(harness, monkeypatch):
    _reply(monkeypatch, SILENT_NO_ROUTE)
    _fire_ack("T0", harness)
    _run("T1")
    assert harness.cues == []


def test_cue_plays_after_the_ack_not_over_it(harness, monkeypatch):
    # Incident shape: the reply lands ~270 ms into a ~1 s "will do".
    harness.ack_play_s = 0.3
    _reply(monkeypatch, SILENT_NO_ROUTE)
    _fire_ack("T1", harness)
    _run("T1")
    assert harness.events == ["ack_start", "ack_end", "didnt"]


def test_newer_wake_during_the_ack_cancels_the_cue(harness, monkeypatch):
    # The reply is processed before the new wake; the wake lands mid-ack.
    harness.ack_play_s = 0.3
    harness.during_ack = lambda: audio_playback.set_active_epoch(2)
    _reply(monkeypatch, SILENT_NO_ROUTE)
    _fire_ack("T1", harness)
    _run("T1", epoch=1)
    _wait_ack_done(harness)
    assert harness.cues == []


def test_silent_no_route_before_the_ack_fires_cancels_the_ack(harness, monkeypatch):
    _reply(monkeypatch, SILENT_NO_ROUTE)
    ack.schedule_deferred_ack(150, turn_id="T1")
    _run("T1")
    time.sleep(0.35)
    assert harness.events == []


def test_early_reply_only_cancels_its_own_turns_ack(harness, monkeypatch):
    _reply(monkeypatch, SILENT_NO_ROUTE)
    ack.schedule_deferred_ack(150, turn_id="T2")
    _run("T1")
    time.sleep(0.35)
    assert harness.events == ["ack_start", "ack_end"]


def test_early_reply_with_speech_keeps_the_ack(harness, monkeypatch):
    body = {"ok": True, "tool": "play", "result": {"state": "playing"}}
    _reply(monkeypatch, body)
    ack.schedule_deferred_ack(150, turn_id="T1")
    _run("T1")
    time.sleep(0.35)
    assert harness.events == ["ack_start", "ack_end"]


def test_fixture_mode_never_retracts(harness, monkeypatch):
    # wake-word-loop: the i-didnt-catch-that cue is unreachable in fixture mode.
    _reply(monkeypatch, SILENT_NO_ROUTE)
    _fire_ack("T1", harness)
    _run("T1", input_mode="fixture")
    assert harness.cues == []
