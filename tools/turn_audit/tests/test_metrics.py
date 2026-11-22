import pytest

from classify import Classification
from metrics import build_metrics


def test_build_metrics_shape_and_success_rate():
    classifications = [
        Classification("non_command", "r"),
        Classification("non_command", "r"),
        Classification("success", "r"),
        Classification("success", "r"),
        Classification("success", "r"),
        Classification("failure:vad-bail", "r"),
        Classification("failure:vad-bail", "r"),
        Classification("failure:misroute", "r"),
        Classification("failure:skill-error", "r"),
    ]
    m = build_metrics(date="2026-07-24", classifications=classifications, salvaged_count=1, fuzzy_strip_count=2, turn_records=[])
    assert m["date"] == "2026-07-24"
    assert m["turns"] == 9
    assert m["non_commands"] == 2
    assert m["commands"] == 7
    assert m["successes"] == 3
    assert m["failures"] == 4
    assert m["success_rate"] == round(3 / 7, 4)
    assert m["failure_buckets"] == {
        "vad-bail": 2, "asr-divergence": 0, "misroute": 1, "skill-error": 1, "tts-error": 0,
    }
    assert m["salvaged_state_changes"] == 1
    assert m["fuzzy_wake_strips"] == 2
    assert m["loki_truncated"] is False


# spec: turn-audit/zero-commands-does-not-divide-by-zero
def test_build_metrics_zero_commands_no_divide_by_zero():
    classifications = [Classification("non_command", "r"), Classification("non_command", "r")]
    m = build_metrics(date="2026-07-24", classifications=classifications, turn_records=[])
    assert m["commands"] == 0
    assert m["success_rate"] == 0.0


def test_build_metrics_empty_day():
    m = build_metrics(date="2026-07-24", classifications=[], turn_records=[])
    assert m["turns"] == 0
    assert m["success_rate"] == 0.0
    assert m["loki_truncated"] is False


def test_build_metrics_loki_truncated_flag_propagates():
    m = build_metrics(date="2026-07-24", classifications=[], loki_truncated=True, turn_records=[])
    assert m["loki_truncated"] is True


def test_unobserved_turns_are_counted_but_kept_out_of_success_rate():
    classifications = [
        Classification("non_command", "r"),
        Classification("success", "r"),
        Classification("failure:misroute", "r"),
        Classification("unobserved", "no logs shipped for this turn (Loki gap)"),
        Classification("unobserved", "no logs shipped for this turn (Loki gap)"),
    ]
    m = build_metrics(date="2026-09-13", classifications=classifications, orphan_span_turn_ids=7, turn_records=[])
    assert m["turns"] == 5
    assert m["unobserved"] == 2
    assert m["commands"] == 2
    assert m["failures"] == 1
    assert m["success_rate"] == 0.5
    assert m["orphan_span_turn_ids"] == 7


def test_metrics_default_unobserved_and_orphans_zero():
    m = build_metrics(date="2026-07-24", classifications=[], turn_records=[])
    assert m["unobserved"] == 0
    assert m["orphan_span_turn_ids"] == 0


# ── per-dispatch-path wake latency (shared vectors with latency-waterfall) ────

import json as _json
from pathlib import Path as _Path

from metrics import dispatch_path
from span_parse import parse_span_line
from turns import TurnRecord

_VECTORS = _json.loads(
    (_Path(__file__).resolve().parents[3] / "scripts" / "fixtures" / "dispatch_path_vectors.json").read_text()
)["vectors"]


def _record(turn_id, spans):
    lines = [_json.dumps({"schema": "radiobox.span/v1", "turn_id": turn_id, **s}) for s in spans]
    parsed = [parse_span_line(line) for line in lines]
    assert all(p is not None for p in parsed)
    return TurnRecord(turn_id=turn_id, spans=parsed)


def test_dispatch_path_matches_shared_vectors_via_parsed_spans():
    for i, v in enumerate(_VECTORS):
        assert dispatch_path(_record(f"t{i}", v["spans"]).spans) == v["expected"], v["name"]


def _timed(turn_id, wake_stage, confirm_ms=None, audio_ms=None):
    base = 1_000_000_000_000
    spans = [{"stage": wake_stage, "component": "satellite", "t_start_unix_ns": base, "dur_ms": 100, "ok": True, "attrs": {}}]
    if confirm_ms is not None:
        spans.append({"stage": "orch.tts.confirm", "component": "orchestrator",
                      "t_start_unix_ns": base + (confirm_ms - 10) * 1_000_000, "dur_ms": 10, "ok": True, "attrs": {}})
    if audio_ms is not None:
        spans.append({"stage": "resolver.mpv.first_playing", "component": "resolver",
                      "t_start_unix_ns": base + (audio_ms - 10) * 1_000_000, "dur_ms": 10, "ok": True, "attrs": {}})
    return _record(turn_id, spans)


def test_build_metrics_per_path_latency_percentiles():
    records = [_timed(f"w{i}", "wake.capture", ms, ms + 1000) for i, ms in enumerate([500, 100, 300, 200, 400])]
    records += [_timed(f"b{i}", "wake.capture_after_boop", ms) for i, ms in enumerate([2000, 1000, 3000])]
    records.append(_timed("x", "wake.capture"))  # no confirm, no audio
    m = build_metrics(date="2026-11-12", classifications=[], turn_records=records)
    # nearest-rank: n=5 → p50 rank round(2.5)=2, p95 rank 5
    assert m["wake_to_confirm_ms"] == {
        "window1": {"n": 5, "p50": 200, "p95": 500},
        "after_boop": {"n": 3, "p50": 2000, "p95": 3000},
        "empty_strip": {"n": 0, "p50": None, "p95": None},
        "other": {"n": 0, "p50": None, "p95": None},
        "missing": 1,
    }
    assert m["wake_to_first_audio_ms"] == {
        "window1": {"n": 5, "p50": 1200, "p95": 1500},
        "after_boop": {"n": 0, "p50": None, "p95": None},
        "empty_strip": {"n": 0, "p50": None, "p95": None},
        "other": {"n": 0, "p50": None, "p95": None},
        "missing": 4,
    }


def test_build_metrics_empty_day_has_per_path_keys():
    m = build_metrics(date="2026-11-12", classifications=[], turn_records=[])
    for key in ("wake_to_confirm_ms", "wake_to_first_audio_ms"):
        assert m[key]["missing"] == 0
        for p in ("window1", "after_boop", "empty_strip", "other"):
            assert m[key][p] == {"n": 0, "p50": None, "p95": None}


def test_build_metrics_requires_turn_records():
    # A caller that forgets the turn records (e.g. the nightly cli wiring
    # reverted) must fail loudly, not push every path as {n: 0} with
    # missing: 0 on a day that had real turns.
    with pytest.raises(TypeError):
        build_metrics(date="2026-11-12", classifications=[])
