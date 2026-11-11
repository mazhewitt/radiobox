"""Unit tests for the prod-corpus ASR eval set builder (asr_eval.py)."""
from __future__ import annotations

import io
import wave

import pytest

from asr_eval import (
    EXTRA_CLIP_PREROLL_MS,
    EvalItem,
    exclusion_reason,
    pick_holdout,
    prod_input_trim_ms,
    read_gold,
    stratum,
    trim_wav,
    upsert_gold,
    window1_bailed,
)
from span_parse import Span


def _wav(n_samples: int, rate: int = 16000) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(b"".join(i.to_bytes(2, "little", signed=True) for i in range(n_samples)))
    return buf.getvalue()


def _span(turn_id: str, stage: str, **attrs) -> Span:
    return Span(
        schema="radiobox.span/v1",
        turn_id=turn_id,
        component="wakeword",
        stage=stage,
        t_start_unix_ns=0,
        dur_ms=0,
        ok=True,
        attrs=attrs,
    )


def _rec(**kw) -> dict:
    base = {
        "turn_id": "t1",
        "bucket": "success",
        "prod_raw_transcript": "hey jarvis, play radio 4.",
        "prod_stripped_transcript": "play radio 4.",
    }
    base.update(kw)
    return base


class TestProdInputTrim:
    # The satellite saves clips with 2000 ms preroll but sends ASR only
    # 600 ms (satellite/src/config.py), from the 2026-08-09 Pi deploy on.
    def test_before_cutover_clip_is_prod_input(self):
        assert prod_input_trim_ms("2026-08-08") == 0

    def test_after_cutover_drops_the_extra_clip_preroll(self):
        assert prod_input_trim_ms("2026-08-10") == EXTRA_CLIP_PREROLL_MS == 1400

    def test_cutover_day_is_ambiguous_and_excluded(self):
        assert prod_input_trim_ms("2026-08-09") is None


class TestTrimWav:
    def test_drops_leading_ms_and_keeps_format(self):
        out = trim_wav(_wav(32000), 1400)
        with wave.open(io.BytesIO(out)) as w:
            assert (w.getframerate(), w.getnchannels(), w.getsampwidth()) == (16000, 1, 2)
            assert w.getnframes() == 32000 - 22400
            first = int.from_bytes(w.readframes(1), "little", signed=True)
        assert first == 22400  # sample index 22400 is now the first sample

    def test_zero_trim_is_identity_on_samples(self):
        src = _wav(1000)
        with wave.open(io.BytesIO(trim_wav(src, 0))) as w:
            assert w.getnframes() == 1000


    def test_drops_the_post_window_1_tail_prod_asr_never_heard(self):
        # .scratch/satellite-post-wake-endpointing/01: clip = preroll +
        # window 1 + 1500 ms tail; prod ASR got preroll + window 1 only.
        from pathlib import Path

        fixture = Path(__file__).parent / "fixtures" / "wake_clip_with_tail.wav"
        out = trim_wav(fixture.read_bytes(), 5)  # 5 ms = 80 samples
        with wave.open(io.BytesIO(out)) as w:
            assert w.getnframes() == 320 - 80


class TestWindow1Bailed:
    def test_reads_the_first_capture_window_only(self):
        spans = [
            _span("a", "wake.capture", vad_no_speech_bailed=True),
            _span("a", "wake.capture_after_boop", vad_no_speech_bailed=False),
            _span("b", "wake.capture", vad_no_speech_bailed=False),
            _span("c", "orch.recv"),
        ]
        assert window1_bailed(spans) == {"a": True, "b": False}


class TestExclusionReason:
    def test_eligible_command_turn(self):
        assert exclusion_reason(_rec(), date="2026-09-01", w1_bailed={"t1": False}) is None

    def test_no_prod_transcript(self):
        assert exclusion_reason(
            _rec(prod_raw_transcript=None), date="2026-09-01", w1_bailed={"t1": False}
        ) == "no prod transcript"

    def test_cutover_day(self):
        assert exclusion_reason(_rec(), date="2026-08-09", w1_bailed={"t1": False}) == (
            "preroll cutover day"
        )

    def test_window1_bailed_means_prod_heard_unstored_audio(self):
        assert exclusion_reason(_rec(), date="2026-09-01", w1_bailed={"t1": True}) == (
            "window 1 bailed (prod transcribed window 2, not in clip)"
        )

    def test_missing_capture_span_is_excluded_not_guessed(self):
        assert exclusion_reason(_rec(), date="2026-09-01", w1_bailed={}) == "no wake.capture span"


class TestStratum:
    def test_divergence_wins(self):
        assert stratum(_rec(bucket="failure:asr-divergence", prod_stripped_transcript="stop")) == (
            "divergence"
        )

    @pytest.mark.parametrize("text", ["stop.", "next", "turn it up", "louder please"])
    def test_short_commands(self, text):
        assert stratum(_rec(prod_stripped_transcript=text)) == "short"

    @pytest.mark.parametrize(
        "text",
        [
            "play charli xcx on spotify.",
            "put oat milk on the shopping list.",
            "play the bbc world service",
        ],
    )
    def test_entity_commands(self, text):
        assert stratum(_rec(prod_stripped_transcript=text)) == "entity"

    def test_ordinary(self):
        assert stratum(_rec(prod_stripped_transcript="what's the weather like this week?")) == (
            "ordinary"
        )


def _items(n: int, s: str) -> list[EvalItem]:
    return [EvalItem(clip=f"{s}{i:03d}.wav", turn_id=f"{s}{i}", date="2026-09-01", stratum=s)
            for i in range(n)]


class TestPickHoldout:
    def test_meets_quotas_and_is_deterministic(self):
        pool = _items(60, "divergence") + _items(40, "short") + _items(80, "entity")
        quotas = {"divergence": 40, "short": 25, "entity": 35}
        a = pick_holdout(pool, quotas, seed=1)
        assert pick_holdout(pool, quotas, seed=1) == a
        counts = {s: sum(i.stratum == s for i in a) for s in quotas}
        assert counts == quotas

    def test_shortfall_is_filled_from_other_strata_to_keep_the_total(self):
        pool = _items(10, "divergence") + _items(40, "short") + _items(80, "entity")
        picked = pick_holdout(pool, {"divergence": 40, "short": 25, "entity": 35}, seed=1)
        assert len(picked) == 100
        assert sum(i.stratum == "divergence" for i in picked) == 10


class TestGold:
    def test_upsert_round_trips_and_overwrites(self, tmp_path):
        p = tmp_path / "gold.csv"
        upsert_gold(p, clip="a.wav", turn_id="t1", gold="hey jarvis, stop", flag="ok")
        upsert_gold(p, clip="b.wav", turn_id="t2", gold="", flag="media")
        upsert_gold(p, clip="a.wav", turn_id="t1", gold="hey jarvis, stop playing", flag="ok")
        rows = read_gold(p)
        assert [(r["clip"], r["gold"], r["flag"]) for r in rows] == [
            ("a.wav", "hey jarvis, stop playing", "ok"),
            ("b.wav", "", "media"),
        ]

    def test_rejects_unknown_flag(self, tmp_path):
        with pytest.raises(ValueError):
            upsert_gold(tmp_path / "g.csv", clip="a.wav", turn_id="t", gold="x", flag="maybe")


class TestGoldSource:
    def test_source_defaults_to_human_and_auto_is_recorded(self, tmp_path):
        p = tmp_path / "gold.csv"
        upsert_gold(p, clip="a.wav", turn_id="t1", gold="hey jarvis, stop", flag="ok")
        upsert_gold(p, clip="b.wav", turn_id="t2", gold="jarvis, next", flag="ok", source="auto")
        assert [(r["clip"], r["source"]) for r in read_gold(p)] == [("a.wav", "human"), ("b.wav", "auto")]
