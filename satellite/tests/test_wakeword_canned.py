"""Tests for the canned-phrase manifest loader and the speech-end tick +
deferred-ack scheduler.

See openspec change `defer-speech-ack-with-tick`: the old eager
`play_canned_ack()` is gone; speech-end now fires a non-speech tick and
schedules a randomly-chosen ack WAV to play at +grace_ms IF no
result-bearing dispatch arrives first.
"""
from __future__ import annotations

import logging
import time
import wave
from pathlib import Path

import numpy as np
import pytest

import ack
import audio_playback
import canned
import wakeword
from config import Config
from tests.conftest import build_cfg


REPO_ROOT = Path(__file__).resolve().parents[2]
CANNED_DIR = REPO_ROOT / "sounds" / "canned"


def _cfg(*, tick_enabled: bool = True, tick_volume_db: float = 0.0,
         ack_grace_ms: int = 1500) -> Config:
    return build_cfg(
        capture_ms=1000,
        ack_grace_ms=ack_grace_ms,
        tick_enabled=tick_enabled,
        tick_volume_db=tick_volume_db,
    )


# --- manifest loader (unchanged behaviour) --------------------------------


def test_repo_canned_manifest_loads_with_acks():
    manifest_path = CANNED_DIR / "manifest.toml"
    if not manifest_path.exists():
        pytest.skip(f"manifest missing: {manifest_path}")

    sections = canned.load_canned_manifest(CANNED_DIR)

    assert "acks" in sections, f"manifest must define [acks]; got {list(sections)}"
    ack_paths = sections["acks"]
    assert ack_paths, "expected at least one ack WAV in [acks]"
    for path in ack_paths:
        assert path.exists(), f"ack WAV missing on disk: {path}"
        assert path.suffix == ".wav"


def test_repo_canned_manifest_includes_tick_cue():
    """defer-speech-ack-with-tick: the [cues] section must include tick."""
    manifest_path = CANNED_DIR / "manifest.toml"
    if not manifest_path.exists():
        pytest.skip(f"manifest missing: {manifest_path}")

    sections = canned.load_canned_manifest(CANNED_DIR)

    assert "cues" in sections, f"manifest must define [cues]; got {list(sections)}"
    cue_paths = sections["cues"]
    assert any(p.name == "tick.wav" for p in cue_paths), (
        f"[cues] must include the tick asset; got {[p.name for p in cue_paths]}"
    )


def test_committed_tick_wav_satisfies_spec_constraints():
    """defer-speech-ack-with-tick "Tick is sonically distinct from the boop"
    scenario lists hard constraints on the committed asset. Assert them on
    the actual committed WAV so a regenerate with bad params fails CI."""
    tick_path = CANNED_DIR / "tick.wav"
    boop_path = CANNED_DIR / "boop.wav"
    if not tick_path.exists() or not boop_path.exists():
        pytest.skip(f"cue WAVs missing: {tick_path} / {boop_path}")

    with wave.open(str(tick_path), "rb") as wf:
        tick_rate = wf.getframerate()
        tick_n = wf.getnframes()
        tick_raw = wf.readframes(tick_n)
    with wave.open(str(boop_path), "rb") as wf:
        boop_rate = wf.getframerate()
        boop_n = wf.getnframes()
        boop_raw = wf.readframes(boop_n)

    # Hard ceiling: ≤120 ms total duration.
    tick_dur_ms = 1000.0 * tick_n / tick_rate
    assert tick_dur_ms <= 120.0, (
        f"tick.wav duration {tick_dur_ms:.1f} ms exceeds 120 ms ceiling"
    )

    # Spectral centre frequency ≥200 Hz below boop's.
    tick_pcm = np.frombuffer(tick_raw, dtype=np.int16).astype(np.float64) / 32768.0
    boop_pcm = np.frombuffer(boop_raw, dtype=np.int16).astype(np.float64) / 32768.0
    tick_spec = np.abs(np.fft.rfft(tick_pcm))
    tick_freqs = np.fft.rfftfreq(len(tick_pcm), 1.0 / tick_rate)
    boop_spec = np.abs(np.fft.rfft(boop_pcm))
    boop_freqs = np.fft.rfftfreq(len(boop_pcm), 1.0 / boop_rate)
    tick_centre = float(tick_freqs[np.argmax(tick_spec)])
    boop_centre = float(boop_freqs[np.argmax(boop_spec)])
    assert boop_centre - tick_centre >= 200.0, (
        f"tick centre {tick_centre:.1f} Hz must be ≥200 Hz below boop centre "
        f"{boop_centre:.1f} Hz (got delta {boop_centre - tick_centre:.1f} Hz)"
    )

    # Percussive envelope: peak amplitude in the LAST 10 ms of the tone must
    # be substantially below the FIRST 10 ms — a sustained sine like boop
    # would have ~equal peaks here. We sample within the tone, not the
    # trailing silence.
    w = int(tick_rate * 0.01)  # 10 ms window
    tick_tone_end = int(tick_rate * 0.07)  # near end of tone (before silence)
    first_peak = np.abs(tick_pcm[:w]).max()
    end_peak = np.abs(tick_pcm[tick_tone_end - w : tick_tone_end]).max()
    assert end_peak < first_peak * 0.5, (
        f"tick envelope must be percussive: end-of-tone peak {end_peak:.3f} "
        f"must be <50% of first-10ms peak {first_peak:.3f}"
    )


def test_load_canned_manifest_warns_on_missing_wav(tmp_path, caplog):
    canned_dir = tmp_path / "canned"
    canned_dir.mkdir()
    (canned_dir / "manifest.toml").write_text(
        '[acks]\nphrase_present = "Hello."\nphrase_absent = "Missing."\n'
    )
    (canned_dir / "phrase_present.wav").write_bytes(b"RIFF" + b"\x00" * 40)

    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        sections = canned.load_canned_manifest(canned_dir)

    assert sections["acks"] == [canned_dir / "phrase_present.wav"]
    assert any("phrase_absent" in r.message for r in caplog.records), (
        f"expected WARN about missing phrase_absent.wav; "
        f"got {[r.message for r in caplog.records]}"
    )


def test_load_canned_manifest_missing_dir_returns_empty(tmp_path, caplog):
    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        sections = canned.load_canned_manifest(tmp_path / "does-not-exist")

    assert sections == {}
    assert any("canned manifest missing" in r.message for r in caplog.records)


# spec: wake-word-loop/empty-manifest-returns-503
@pytest.mark.parametrize("body", [b"", b"\n  # only a comment\n"])
def test_load_manifest_views_warns_on_empty_manifest(tmp_path, caplog, body):
    manifest = tmp_path / "manifest.toml"
    manifest.write_bytes(body)
    with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
        views = canned._load_manifest_views(tmp_path)
        sections = canned.load_canned_manifest(tmp_path)

    assert views == ({}, {})
    assert sections == {}
    warns = [
        r for r in caplog.records
        if r.levelno == logging.WARNING
        and "empty" in r.getMessage()
        and str(manifest) in r.getMessage()
    ]
    assert len(warns) == 2, f"got {[r.getMessage() for r in caplog.records]}"


# --- play_tick ------------------------------------------------------------


def test_play_tick_noop_when_disabled(monkeypatch, tmp_path):
    fake_wav = tmp_path / "tick.wav"
    fake_wav.write_bytes(b"RIFF")
    started: list = []

    def fake_start(self):
        started.append(self)

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {"tick": fake_wav})
        m.setattr(wakeword.threading.Thread, "start", fake_start)
        ack.play_tick(_cfg(tick_enabled=False))

    assert started == [], "play_tick must not spawn a thread when disabled"


def test_play_tick_noop_when_asset_missing(monkeypatch):
    started: list = []

    def fake_start(self):
        started.append(self)

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {})  # no tick id
        m.setattr(wakeword.threading.Thread, "start", fake_start)
        ack.play_tick(_cfg(tick_enabled=True))

    assert started == [], "play_tick must no-op when tick asset is missing"


def test_play_tick_spawns_thread_when_enabled_and_asset_present(monkeypatch, tmp_path):
    fake_wav = tmp_path / "tick.wav"
    fake_wav.write_bytes(b"RIFF")
    started: list = []

    def fake_start(self):
        started.append(self)

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {"tick": fake_wav})
        m.setattr(wakeword.threading.Thread, "start", fake_start)
        ack.play_tick(_cfg(tick_enabled=True))

    assert len(started) == 1
    thread = started[0]
    assert thread.daemon is True
    assert thread._target is ack._play_tick_blocking
    # args = (path, volume_db) — both must thread through.
    assert thread._args == (fake_wav, 0.0)


def test_play_tick_passes_volume_db(monkeypatch, tmp_path):
    fake_wav = tmp_path / "tick.wav"
    fake_wav.write_bytes(b"RIFF")
    started: list = []

    def fake_start(self):
        started.append(self)

    with monkeypatch.context() as m:
        m.setattr(canned, "_CANNED_BY_ID", {"tick": fake_wav})
        m.setattr(wakeword.threading.Thread, "start", fake_start)
        ack.play_tick(_cfg(tick_enabled=True, tick_volume_db=6.0))

    assert started[0]._args == (fake_wav, 6.0)


def test_play_tick_blocking_logs_warn_on_playback_failure(monkeypatch, tmp_path, caplog):
    """tick.playback_failed at WARN — does NOT raise."""
    tick = tmp_path / "tick.wav"
    tick.write_bytes(b"RIFF")  # malformed WAV; wave.open will raise

    def fake_play_wav_blocking(path):
        raise RuntimeError("simulated audio sink failure")

    with monkeypatch.context() as m:
        m.setattr(audio_playback, "_play_wav_blocking", fake_play_wav_blocking)
        with caplog.at_level(logging.WARNING, logger="radiobox.wakeword"):
            # volume_db = 0 → routes through _play_wav_blocking directly.
            ack._play_tick_blocking(tick, 0.0)

    assert any("tick.playback_failed" in r.message for r in caplog.records), (
        f"expected tick.playback_failed WARN; "
        f"got {[r.message for r in caplog.records]}"
    )


# --- deferred-ack scheduler -----------------------------------------------


def _reset_ack_state():
    """Cancel any pending state from a prior test."""
    ack.cancel_pending_ack("test_reset")


def test_schedule_deferred_ack_noop_when_acks_empty(monkeypatch):
    _reset_ack_state()
    timers: list = []

    real_timer = wakeword.threading.Timer

    def fake_timer(*a, **kw):
        t = real_timer(*a, **kw)
        timers.append(t)
        return t

    with monkeypatch.context() as m:
        m.setattr(canned, "_ACK_PATHS", [])
        m.setattr(wakeword.threading, "Timer", fake_timer)
        ack.schedule_deferred_ack(50)

    assert timers == [], "schedule_deferred_ack must no-op when [acks] is empty"


def test_schedule_deferred_ack_fires_at_grace_ms(monkeypatch, tmp_path):
    _reset_ack_state()
    fake_ack = tmp_path / "aye_alright.wav"
    fake_ack.write_bytes(b"RIFF")
    played: list[Path] = []

    def fake_play_wav_blocking(path):
        played.append(path)

    with monkeypatch.context() as m:
        m.setattr(canned, "_ACK_PATHS", [fake_ack])
        m.setattr(audio_playback, "_play_wav_blocking", fake_play_wav_blocking)
        ack.schedule_deferred_ack(50)
        # Wait for the timer to fire and the body to run.
        for _ in range(100):
            if played:
                break
            time.sleep(0.01)

    assert played == [fake_ack], (
        f"deferred ack must fire at +grace_ms; played={played}"
    )


def test_cancel_pending_ack_before_fire_logs_cancelled_by_result(monkeypatch, tmp_path, caplog):
    _reset_ack_state()
    fake_ack = tmp_path / "ack.wav"
    fake_ack.write_bytes(b"RIFF")
    played: list[Path] = []

    def fake_play_wav_blocking(path):
        played.append(path)

    with monkeypatch.context() as m:
        m.setattr(canned, "_ACK_PATHS", [fake_ack])
        m.setattr(audio_playback, "_play_wav_blocking", fake_play_wav_blocking)
        with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
            # Long grace so we can cancel before it fires.
            ack.schedule_deferred_ack(5000)
            time.sleep(0.05)
            ack.cancel_pending_ack("play_canned")
            # Wait past what the timer would have been, to be sure.
            time.sleep(0.1)

    assert played == [], (
        f"pre-fire cancel must prevent playback; played={played}"
    )
    assert any(
        "ack.cancelled_by_result" in r.message and "play_canned" in r.message
        for r in caplog.records
    ), f"expected ack.cancelled_by_result INFO; got {[r.message for r in caplog.records]}"


def test_cancel_pending_ack_after_fire_logs_inside_window(monkeypatch, tmp_path, caplog):
    """When the timer has already fired (body running playback), a cancel
    arriving inside the playback window logs `ack.fired_then_result_inside_window`
    with elapsed-ms since fire. The ack plays to completion."""
    _reset_ack_state()
    fake_ack = tmp_path / "ack.wav"
    fake_ack.write_bytes(b"RIFF")
    play_started = wakeword.threading.Event()
    play_can_finish = wakeword.threading.Event()
    played: list[Path] = []

    def slow_play(path):
        played.append(path)
        play_started.set()
        # Block until the test releases us; this models the ack WAV still
        # being audible when the result-bearing cancel arrives.
        play_can_finish.wait(timeout=2)

    with monkeypatch.context() as m:
        m.setattr(canned, "_ACK_PATHS", [fake_ack])
        m.setattr(audio_playback, "_play_wav_blocking", slow_play)
        with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
            ack.schedule_deferred_ack(20)
            assert play_started.wait(timeout=2), "ack body did not start"
            # Give the body a few ms of "play time" before we cancel.
            time.sleep(0.03)
            ack.cancel_pending_ack("play_canned")
            play_can_finish.set()
            # Let the body finish.
            time.sleep(0.05)

    assert played == [fake_ack], "ack must play through despite mid-flight cancel"
    assert any(
        "ack.fired_then_result_inside_window" in r.message and "play_canned" in r.message
        for r in caplog.records
    ), (
        f"expected fired_then_result_inside_window INFO; "
        f"got {[r.message for r in caplog.records]}"
    )


def test_cancel_pending_ack_idempotent_when_nothing_pending(caplog):
    _reset_ack_state()
    with caplog.at_level(logging.INFO, logger="radiobox.wakeword"):
        ack.cancel_pending_ack("play_canned")
        ack.cancel_pending_ack("play_canned")
    # Neither call should log a cancelled_by_result event (nothing was pending).
    assert not any(
        "ack.cancelled_by_result" in r.message for r in caplog.records
    ), f"idempotent cancel must not log when nothing pending; got {[r.message for r in caplog.records]}"


def test_schedule_deferred_ack_cancel_and_rearm(monkeypatch, tmp_path):
    """A second schedule cancels the first and arms a new timer — only the
    second timer fires."""
    _reset_ack_state()
    fake_ack = tmp_path / "ack.wav"
    fake_ack.write_bytes(b"RIFF")
    played: list[Path] = []

    def fake_play_wav_blocking(path):
        played.append(path)

    with monkeypatch.context() as m:
        m.setattr(canned, "_ACK_PATHS", [fake_ack])
        m.setattr(audio_playback, "_play_wav_blocking", fake_play_wav_blocking)
        # First schedule with a long grace, then rapidly re-schedule with a
        # short grace. Only one playback should occur.
        ack.schedule_deferred_ack(5000)
        time.sleep(0.02)
        ack.schedule_deferred_ack(40)
        for _ in range(100):
            if played:
                break
            time.sleep(0.01)
        time.sleep(0.05)  # give the first (cancelled) timer's would-be time too

    assert len(played) == 1, (
        f"cancel-and-rearm must produce exactly one playback; played={played}"
    )
