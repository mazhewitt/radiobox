"""Table tests for the unified canned-cue dispatcher (canned.play_cue /
canned.cue_available) — architecture-debt-survey/09 seam S2."""
from __future__ import annotations

import logging
from pathlib import Path

import pytest

import audio_playback
import canned


@pytest.fixture
def started(monkeypatch):
    threads: list = []
    monkeypatch.setattr(canned.threading.Thread, "start", lambda self: threads.append(self))
    return threads


@pytest.fixture
def lookup(monkeypatch, tmp_path):
    table = {"boop": tmp_path / "boop.wav", "tick": tmp_path / "tick.wav"}
    monkeypatch.setattr(canned, "_CANNED_BY_ID", table)
    return table


@pytest.mark.parametrize("phrase_id", ["boop", "tick"])
def test_known_id_plays(lookup, started, phrase_id):
    assert canned.play_cue(phrase_id) is True
    assert len(started) == 1
    t = started[0]
    assert t.daemon is True
    assert t._target is audio_playback._play_wav_blocking
    assert t._args == (lookup[phrase_id],)
    assert t._kwargs == {}


def test_unknown_id_returns_false_and_warns_once(lookup, started, caplog):
    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        assert canned.play_cue("nope") is False
        assert canned.play_cue("nope") is False
    assert started == []
    warns = [r for r in caplog.records if "nope" in r.getMessage()]
    assert len(warns) == 1, [r.getMessage() for r in caplog.records]


def test_warn_once_is_per_phrase_id(lookup, started, caplog):
    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        canned.play_cue("nope-a")
        canned.play_cue("nope-b")
    assert len([r for r in caplog.records if "nope-" in r.getMessage()]) == 2


def test_unknown_id_silent_when_warning_disabled(lookup, started, caplog):
    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        assert canned.play_cue("nope", warn_if_missing=False) is False
    assert caplog.records == []


@pytest.mark.parametrize("volume_db", [0.0, -6.0, 3.5])
def test_volume_db_is_passed_through(lookup, started, volume_db):
    assert canned.play_cue("tick", volume_db=volume_db) is True
    t = started[0]
    assert t._target is canned._play_cue_scaled_blocking
    assert t._args == (lookup["tick"], volume_db)


def test_request_epoch_tracks_result(lookup, started):
    assert canned.play_cue("boop", request_epoch=7) is True
    assert started[0]._kwargs == {"track_result": True, "request_epoch": 7}


@pytest.mark.parametrize(
    "phrase_id,expected", [("boop", True), ("tick", True), ("nope", False)]
)
def test_cue_available_reflects_manifest(lookup, phrase_id, expected):
    assert canned.cue_available(phrase_id) is expected


def test_late_boop_available_is_cue_available_boop(monkeypatch):
    monkeypatch.setattr(canned, "_CANNED_BY_ID", {})
    assert canned.late_boop_available() is False
    monkeypatch.setattr(canned, "_CANNED_BY_ID", {"boop": Path("/x/boop.wav")})
    assert canned.late_boop_available() is True
