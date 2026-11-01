"""Unit tests for ASR eval scoring (asr_eval_score.py)."""
from __future__ import annotations

import pytest

from asr_eval_score import command, normalise, score_model, strip_wakeword, wer


class TestStripWakeword:
    # Mirrors crates/radiobox-orchestrator/src/wake_phrase.rs strip_wakeword.
    @pytest.mark.parametrize(
        "heard, expected",
        [
            ("hey jarvis play radio 4", "play radio 4"),
            ("- nothing. - hey, jarvis. stop", "stop"),          # last match wins
            ("my job is resume playing.", "resume playing."),    # fuzzy table
            ("good job, add honey", "add honey"),
            ("jarvis, add oats", "add oats"),                    # bare leading j-word
            ("now this is play radio 4", "play radio 4"),
            ("happy jarvis.", ""),                               # wake-only utterance
            ("play radio 4", "play radio 4"),                    # missed: unchanged
        ],
    )
    def test_strip(self, heard, expected):
        assert strip_wakeword(heard) == expected


class TestNormalise:
    @pytest.mark.parametrize(
        "raw, expected",
        [
            ("Play Radio Four, please!", "play radio 4 please"),
            ("play six music.", "play 6 music"),
            ("Play 1 Extra", "play 1xtra"),
            ("what's   the time?", "what's the time"),
            ("- stop", "stop"),
        ],
    )
    def test_normalise(self, raw, expected):
        assert normalise(raw) == expected


class TestCommand:
    def test_strips_then_normalises(self):
        assert command("Hey Jarvis, play Radio Four.") == "play radio 4"


class TestWer:
    def test_identical(self):
        assert wer("play radio 4", "play radio 4") == 0.0

    def test_one_substitution_in_three(self):
        assert wer("play radio 4", "play radio 5") == pytest.approx(1 / 3)

    def test_empty_reference_with_output_counts_insertions(self):
        assert wer("", "play") == 1.0

    def test_both_empty(self):
        assert wer("", "") == 0.0


class TestScoreModel:
    def test_counts_command_matches_empties_and_media_inventions(self):
        gold = [
            {"clip": "a", "gold": "hey jarvis, stop", "flag": "ok"},
            {"clip": "b", "gold": "hey jarvis, play radio 4", "flag": "ok"},
            {"clip": "c", "gold": "hey jarvis, louder", "flag": "ok"},
            {"clip": "d", "gold": "", "flag": "media"},
            {"clip": "e", "gold": "", "flag": "media"},
        ]
        hyps = {"a": "jarvis stop.", "b": "hey jarvis play radio for", "c": "",
                "d": "play the news", "e": ""}
        s = score_model(gold, hyps)
        assert (s.n_commands, s.command_match, s.empty) == (3, 1, 1)
        assert (s.n_media, s.media_nonempty) == (2, 1)
        assert s.missing == 0

    def test_missing_hypothesis_is_reported_not_scored_as_wrong(self):
        s = score_model([{"clip": "a", "gold": "hey jarvis, stop", "flag": "ok"}], {})
        assert (s.n_commands, s.missing) == (0, 1)
