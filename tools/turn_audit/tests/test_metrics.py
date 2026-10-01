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
    m = build_metrics(date="2026-07-24", classifications=classifications, salvaged_count=1, fuzzy_strip_count=2)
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


def test_build_metrics_zero_commands_no_divide_by_zero():
    classifications = [Classification("non_command", "r"), Classification("non_command", "r")]
    m = build_metrics(date="2026-07-24", classifications=classifications)
    assert m["commands"] == 0
    assert m["success_rate"] == 0.0


def test_build_metrics_empty_day():
    m = build_metrics(date="2026-07-24", classifications=[])
    assert m["turns"] == 0
    assert m["success_rate"] == 0.0
    assert m["loki_truncated"] is False


def test_build_metrics_loki_truncated_flag_propagates():
    m = build_metrics(date="2026-07-24", classifications=[], loki_truncated=True)
    assert m["loki_truncated"] is True


def test_unobserved_turns_are_counted_but_kept_out_of_success_rate():
    classifications = [
        Classification("non_command", "r"),
        Classification("success", "r"),
        Classification("failure:misroute", "r"),
        Classification("unobserved", "no logs shipped for this turn (Loki gap)"),
        Classification("unobserved", "no logs shipped for this turn (Loki gap)"),
    ]
    m = build_metrics(date="2026-09-13", classifications=classifications, orphan_span_turn_ids=7)
    assert m["turns"] == 5
    assert m["unobserved"] == 2
    assert m["commands"] == 2
    assert m["failures"] == 1
    assert m["success_rate"] == 0.5
    assert m["orphan_span_turn_ids"] == 7


def test_metrics_default_unobserved_and_orphans_zero():
    m = build_metrics(date="2026-07-24", classifications=[])
    assert m["unobserved"] == 0
    assert m["orphan_span_turn_ids"] == 0
