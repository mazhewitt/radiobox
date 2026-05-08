"""Tests for the canned-phrase manifest loader and ack playback helper."""
from __future__ import annotations

from pathlib import Path

import pytest

import wakeword


REPO_ROOT = Path(__file__).resolve().parents[2]
CANNED_DIR = REPO_ROOT / "sounds" / "canned"


def test_repo_canned_manifest_loads_with_acks():
    """The committed sounds/canned/manifest.toml resolves an acks list with WAVs on disk."""
    manifest_path = CANNED_DIR / "manifest.toml"
    if not manifest_path.exists():
        pytest.skip(f"manifest missing: {manifest_path}")

    sections = wakeword.load_canned_manifest(CANNED_DIR)

    assert "acks" in sections, f"manifest must define [acks]; got sections {list(sections)}"
    ack_paths = sections["acks"]
    assert ack_paths, "expected at least one ack WAV in [acks]"
    for path in ack_paths:
        assert path.exists(), f"ack WAV missing on disk: {path}"
        assert path.suffix == ".wav"


def test_load_canned_manifest_warns_on_missing_wav(tmp_path, caplog):
    """A manifest entry whose WAV is missing logs a WARN and is skipped, not raised."""
    canned_dir = tmp_path / "canned"
    canned_dir.mkdir()
    (canned_dir / "manifest.toml").write_text(
        '[acks]\nphrase_present = "Hello."\nphrase_absent = "Missing."\n'
    )
    # Only one WAV exists; the other is referenced by the manifest but absent.
    (canned_dir / "phrase_present.wav").write_bytes(b"RIFF" + b"\x00" * 40)

    import logging

    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        sections = wakeword.load_canned_manifest(canned_dir)

    assert sections["acks"] == [canned_dir / "phrase_present.wav"]
    assert any("phrase_absent" in r.message for r in caplog.records), (
        f"expected WARN about missing phrase_absent.wav; got {[r.message for r in caplog.records]}"
    )


def test_load_canned_manifest_missing_dir_returns_empty(tmp_path, caplog):
    """A missing manifest yields {} and a single WARN — never raises."""
    import logging

    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        sections = wakeword.load_canned_manifest(tmp_path / "does-not-exist")

    assert sections == {}
    assert any("canned manifest missing" in r.message for r in caplog.records)


def test_play_canned_ack_noop_when_acks_empty(monkeypatch):
    """play_canned_ack() returns silently when no ack paths are configured."""
    play_calls: list = []

    def fake_thread_start(self):
        play_calls.append(self)

    with monkeypatch.context() as m:
        m.setattr(wakeword, "_ACK_PATHS", [])
        m.setattr(wakeword.threading.Thread, "start", fake_thread_start)
        wakeword.play_canned_ack()

    assert play_calls == [], "play_canned_ack must not spawn a thread when acks list is empty"


def test_play_canned_ack_spawns_thread_when_acks_present(monkeypatch, tmp_path):
    """play_canned_ack() spawns a daemon thread targeting _play_wav_blocking."""
    fake_wav = tmp_path / "ack.wav"
    fake_wav.write_bytes(b"RIFF")  # contents irrelevant — playback is mocked.
    started: list = []

    def fake_start(self):
        started.append(self)

    with monkeypatch.context() as m:
        m.setattr(wakeword, "_ACK_PATHS", [fake_wav])
        m.setattr(wakeword.threading.Thread, "start", fake_start)
        wakeword.play_canned_ack()

    assert len(started) == 1
    thread = started[0]
    assert thread.daemon is True
    assert thread._target is wakeword._play_wav_blocking
    assert thread._args == (fake_wav,)
