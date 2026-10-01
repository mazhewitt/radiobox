"""Unit tests for the verifier feature extractor (no openwakeword, no audio)."""
from __future__ import annotations

import wake_verifier
from wake_replay import FRAME_MS, FRAME_SAMPLES


def _stepper(scores):
    """Fake per-frame step fn: frame i scores scores[i]; its window is a tag
    naming the frame, so a test can see WHICH frame's window came back."""
    calls = []

    def step(frame):
        i = len(calls)
        calls.append(len(frame))
        return scores[i], f"window@{i}"

    return step, calls


def _samples(n_frames, extra=0):
    return [0] * (FRAME_SAMPLES * n_frames + extra)


def test_anchors_on_the_first_frame_at_or_above_confidence():
    step, _ = _stepper([0.1, 0.5, 0.8, 0.95, 0.9])
    anchor = wake_verifier.extract_anchor(_samples(5), step, confidence=0.72)
    assert anchor is not None
    assert anchor.frame_index == 2
    assert anchor.window == "window@2"
    assert anchor.score == 0.8
    assert anchor.offset_ms == 2 * FRAME_MS


def test_a_clip_that_does_not_re_fire_returns_none():
    step, _ = _stepper([0.1, 0.71, 0.0])
    assert wake_verifier.extract_anchor(_samples(3), step, confidence=0.72) is None


def test_gated_frames_do_not_anchor():
    # The VAD gate lives in the detector (oww zeroes gated frames inside
    # predict), so a gated high score reaches us as 0.0 and must not fire.
    step, _ = _stepper([0.0, 0.0, 0.9])
    anchor = wake_verifier.extract_anchor(_samples(3), step, confidence=0.72)
    assert anchor.frame_index == 2


def test_patience_anchors_where_production_would_fire():
    step, _ = _stepper([0.9, 0.1, 0.9, 0.9, 0.9])
    anchor = wake_verifier.extract_anchor(
        _samples(5), step, confidence=0.72, patience=2
    )
    assert anchor.frame_index == 3
    assert anchor.window == "window@3"


def test_streaming_stops_at_the_fire_like_production():
    # Production hands off to the turn at the fire; frames after it never
    # reach the detector, so the extractor must not feed them either.
    step, calls = _stepper([0.1, 0.9, 0.9, 0.9])
    wake_verifier.extract_anchor(_samples(4), step, confidence=0.72)
    assert len(calls) == 2


def test_frames_are_production_sized_and_a_trailing_partial_is_dropped():
    step, calls = _stepper([0.0, 0.0, 0.0])
    assert (
        wake_verifier.extract_anchor(_samples(2, extra=7), step, confidence=0.72)
        is None
    )
    assert calls == [FRAME_SAMPLES, FRAME_SAMPLES]


def test_start_offset_drops_leading_samples_and_offset_stays_clip_relative():
    # Train-only jitter: start streaming `start_offset` samples into the clip.
    seen = []

    def step(frame):
        seen.append(frame[0])
        return (0.9 if len(seen) == 2 else 0.0), "w"

    samples = list(range(FRAME_SAMPLES * 3))
    anchor = wake_verifier.extract_anchor(
        samples, step, confidence=0.72, start_offset=640
    )
    assert seen == [640, 640 + FRAME_SAMPLES]
    # Same convention as wake_replay's peak_offset_ms (frame start), but
    # measured against the clip, not the shifted stream.
    assert anchor.frame_index == 1
    assert anchor.offset_ms == (640 * 1000 // 16000) + FRAME_MS


def test_refire_table_counts_by_label_and_regime():
    rows = [
        ("true_wake", "pre", True),
        ("true_wake", "pre", False),
        ("true_wake", "post", True),
        ("false_wake", "pre", False),
        ("false_wake", "pre", True),
        ("false_wake", "post", True),
    ]
    table = wake_verifier.refire_table(rows)
    assert table[("true_wake", "pre")] == {"n": 2, "fired": 1, "rate": 0.5}
    assert table[("true_wake", "all")] == {"n": 3, "fired": 2, "rate": 2 / 3}
    assert table[("false_wake", "post")] == {"n": 1, "fired": 1, "rate": 1.0}
    assert table[("false_wake", "all")]["fired"] == 2
