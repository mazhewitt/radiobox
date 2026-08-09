"""Unit tests for the wake-clip auto-labeller (wake_labels.py)."""
from __future__ import annotations

import json
from datetime import datetime

from wake_labels import (
    agree,
    build_features,
    jarvis_present,
    load_span_index,
    span_labels,
)


def _span(ts, stage, turn_id, **attrs):
    return json.dumps(
        {"ts": ts, "stage": stage, "turn_id": turn_id, "attrs": attrs}
    )


WAKE_TS = "2026-08-01T10:00:00.000000000Z"


class TestJarvisPresent:
    def test_clean_phrase(self):
        assert jarvis_present("Hey Jarvis, play Radio 4")

    def test_bare_name_with_punctuation(self):
        assert jarvis_present("Jarvis! stop.")

    def test_preroll_truncated_front(self):
        # Preroll is 600 ms; slow utterances lose the leading "hey j".
        assert jarvis_present("arvis what's the time")

    def test_asr_token_split(self):
        assert jarvis_present("jar vis play the news")

    def test_dropped_r(self):
        assert jarvis_present("javis stop")

    def test_empty(self):
        assert not jarvis_present("")

    def test_whisper_silence_hallucination(self):
        assert not jarvis_present("Thank you.")

    def test_small_en_garble_does_not_match(self):
        # small.en's famous rendering — must NOT fuzzy-match, that clip's
        # phrase evidence is genuinely gone and adjudication should see it.
        assert not jarvis_present("my job is done here")

    def test_confusable_words(self):
        assert not jarvis_present("the harvest is in")
        assert not jarvis_present("what a service")


class TestSpanHeuristic:
    def test_speech_in_first_window_is_true(self):
        idx = load_span_index(
            [_span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.9, vad_speech_ms=400)]
        )
        assert span_labels(idx) == {"t1": True}

    def test_speech_only_after_boop_is_true(self):
        idx = load_span_index(
            [
                _span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.9, vad_speech_ms=0),
                _span(
                    "2026-08-01T10:00:03.000000000Z",
                    "wake.capture_after_boop",
                    "t1",
                    vad_speech_ms=250,
                ),
            ]
        )
        assert span_labels(idx) == {"t1": True}

    def test_dispatch_within_window_is_true(self):
        idx = load_span_index(
            [
                _span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.9, vad_speech_ms=0),
                _span("2026-08-01T10:00:05.000000000Z", "wake.dispatch", "t1"),
            ]
        )
        assert span_labels(idx) == {"t1": True}

    def test_retry_wake_within_window_marks_first_true(self):
        idx = load_span_index(
            [
                _span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.9, vad_speech_ms=0),
                _span(
                    "2026-08-01T10:00:10.000000000Z",
                    "wake.capture",
                    "t2",
                    wake_confidence=0.8,
                    vad_speech_ms=0,
                ),
            ]
        )
        assert span_labels(idx)["t1"] is True

    def test_nothing_follows_is_false(self):
        idx = load_span_index(
            [_span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.9, vad_speech_ms=0)]
        )
        assert span_labels(idx) == {"t1": False}

    def test_dispatch_outside_window_is_false(self):
        idx = load_span_index(
            [
                _span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.9, vad_speech_ms=0),
                _span("2026-08-01T10:00:25.000000000Z", "wake.dispatch", "t1"),
            ]
        )
        assert span_labels(idx) == {"t1": False}

    def test_duplicate_archive_lines_deduped(self):
        line = _span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.9, vad_speech_ms=0)
        idx = load_span_index([line, line])
        assert len(idx.events) == 1


class TestAgree:
    def test_matrix(self):
        assert agree(True, True) == "true_wake"
        assert agree(False, False) == "false_wake"
        assert agree(True, False) == "disagreement"
        assert agree(False, True) == "disagreement"

    def test_missing_span_never_auto_labels(self):
        assert agree(None, True) == "disagreement"
        assert agree(None, False) == "disagreement"


class TestBuildFeatures:
    def test_evidence_shape(self):
        idx = load_span_index(
            [
                _span(WAKE_TS, "wake.capture", "t1", wake_confidence=0.91, vad_speech_ms=0,
                      vad_no_speech_bailed="True"),
                _span("2026-08-01T10:00:02.000000000Z", "orch.recv", "t1",
                      route_path="picker_routed", skill="help", secret_attr="dropped"),
                _span("2026-08-01T10:00:30.000000000Z", "wake.capture", "t2",
                      wake_confidence=0.8, vad_speech_ms=100),
            ]
        )
        f = build_features(
            clip_id="20260801T100000Z_t1_c0.91.wav",
            clip_ts=datetime(2026, 8, 1, 10, 0, 0),
            confidence=0.91,
            transcript="rumbling noise",
            idx=idx,
            turn_id="t1",
        )
        assert f["span_label"] is False
        assert f["jarvis_heard"] is False
        assert f["utc_hour"] == 10
        assert f["vad"]["no_speech_bailed"] is True
        stages = [t["stage"] for t in f["turn_timeline"]]
        assert stages == ["wake.capture", "orch.recv"]
        recv = f["turn_timeline"][1]
        assert recv["offset_ms"] == 2000
        assert recv["attrs"]["skill"] == "help"
        assert "secret_attr" not in recv["attrs"]
        assert f["next_wake_gap_s"] == 30.0
        assert f["retries_within_20s"] == 0

    def test_no_span_record(self):
        idx = load_span_index([])
        f = build_features(
            clip_id="c.wav",
            clip_ts=datetime(2026, 8, 1, 5, 0, 0),
            confidence=0.75,
            transcript="",
            idx=idx,
            turn_id="missing",
        )
        assert f["span_label"] is None
        assert f["vad"]["speech_ms"] is None
        assert f["turn_timeline"] == []
