"""Unit tests for the wake-clip replay harness (no openwakeword needed)."""
from __future__ import annotations

import wake_replay
from wake_replay import FRAME_SAMPLES, SAMPLE_RATE, ReplayResult


# --- the fire gate, mirroring detect_loop.run_loop ------------------------


def test_fires_on_first_frame_at_or_above_confidence_without_patience():
    assert wake_replay.fires([0.1, 0.8, 0.2], confidence=0.72) == 1


def test_no_fire_when_nothing_reaches_confidence():
    assert wake_replay.fires([0.1, 0.71, 0.0], confidence=0.72) is None


def test_patience_requires_consecutive_qualifying_frames():
    # Two isolated high frames separated by a low one never reach a streak of 2.
    assert wake_replay.fires([0.9, 0.1, 0.9], confidence=0.72, patience=2) is None
    # Two in a row do, and the fire is reported on the second.
    assert wake_replay.fires([0.9, 0.9, 0.1], confidence=0.72, patience=2) == 1


def test_patience_three_fires_only_on_the_third_consecutive_frame():
    assert wake_replay.fires([0.9] * 3, confidence=0.72, patience=3) == 2
    assert wake_replay.fires([0.9] * 2, confidence=0.72, patience=3) is None


def test_a_sub_threshold_frame_resets_the_streak():
    scores = [0.9, 0.9, 0.0, 0.9, 0.9]
    assert wake_replay.fires(scores, confidence=0.72, patience=3) is None


# --- framing / priming ----------------------------------------------------


def test_score_frames_chunks_into_production_sized_frames():
    samples = [0] * (FRAME_SAMPLES * 3)
    seen = []

    def predict(frame):
        seen.append(len(frame))
        return 0.0

    assert len(wake_replay.score_frames(samples, predict)) == 3
    assert seen == [FRAME_SAMPLES] * 3


def test_score_frames_drops_a_trailing_partial_frame():
    samples = [0] * (FRAME_SAMPLES * 2 + 7)
    assert len(wake_replay.score_frames(samples, lambda f: 0.0)) == 2


def test_priming_prepends_silence_frames():
    samples = [0] * FRAME_SAMPLES
    scores = wake_replay.score_frames(samples, lambda f: 0.0, prime_ms=1000)
    assert len(scores) == 1 + SAMPLE_RATE // FRAME_SAMPLES


def test_peak_offset_is_measured_from_the_start_of_the_real_clip():
    """With 1 s of priming, a peak on the first real frame reports 0 ms --
    not the primed silence's offset."""
    prime_frames = SAMPLE_RATE // FRAME_SAMPLES
    samples = [0] * (FRAME_SAMPLES * 2)
    calls = {"n": 0}

    def predict(frame):
        calls["n"] += 1
        # High only on the first frame after the primed silence.
        return 0.9 if calls["n"] == prime_frames + 1 else 0.0

    res = wake_replay.replay_clip(
        "c.wav", "true_wake", samples, predict, confidence=0.72, prime_ms=1000
    )
    assert res.fired is True
    assert res.peak_offset_ms == 0
    assert res.peak_score == 0.9


def test_replay_clip_reports_no_fire_when_clip_is_shorter_than_one_frame():
    res = wake_replay.replay_clip(
        "short.wav", "true_wake", [0] * 10, lambda f: 1.0, confidence=0.72
    )
    assert res.fired is False and res.peak_score == 0.0


# --- reporting ------------------------------------------------------------


def test_reproduction_report_counts_per_label():
    results = [
        ReplayResult("a", "true_wake", True, 0.9, 80),
        ReplayResult("b", "true_wake", False, 0.3, 80),
        ReplayResult("c", "false_wake", False, 0.01, 80),
    ]
    rep = wake_replay.reproduction_report(results)
    assert rep["true_wake"]["n"] == 2
    assert rep["true_wake"]["fired"] == 1
    assert rep["true_wake"]["rate"] == 0.5
    assert rep["false_wake"]["fired"] == 0


def test_reproduction_report_median_peak_matches_the_600ms_corpus_finding():
    """Guards the interpretation that motivated the longer clip preroll: a
    corpus whose true clips mostly peak below the gate is not replayable."""
    results = [
        ReplayResult(f"t{i}", "true_wake", i < 4, 0.9 if i < 4 else 0.3, 80)
        for i in range(10)
    ]
    rep = wake_replay.reproduction_report(results)
    assert rep["true_wake"]["rate"] == 0.4
    assert rep["true_wake"]["median_peak"] < 0.72


def test_clip_samples_stop_where_window_1_ended():
    """A fire inside the post-window-1 tail (.scratch/satellite-post-wake-
    endpointing/01) is not a reproduction of the detection the clip was
    saved for; replay scores preroll + window 1 unless asked."""
    from pathlib import Path

    raw = (Path(__file__).parent / "fixtures" / "wake_clip_with_tail.wav").read_bytes()
    assert wake_replay.clip_samples(raw) == [1] * 160 + [2] * 160
    assert wake_replay.clip_samples(raw, include_tail=True)[-320:] == [3] * 320
