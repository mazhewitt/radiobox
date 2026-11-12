"""Build the one-line-per-day metrics JSON pushed to Loki."""
from __future__ import annotations

from typing import Any, Iterable

from classify import Classification

FAILURE_BUCKETS = [
    "vad-bail",
    "asr-divergence",
    "misroute",
    "skill-error",
    "tts-error",
]

DISPATCH_PATHS = ("window1", "after_boop", "empty_strip", "other")
WAKE_STAGES = ("wake.capture", "wake.capture_after_boop")


def dispatch_path(spans: Iterable[Any]) -> str:
    """Classify a turn's dispatch path from its span_parse.Span list.

    Copy of scripts/latency-waterfall.py:dispatch_path (which must stay
    standard-library only and works on dicts); both are pinned by
    scripts/fixtures/dispatch_path_vectors.json. Precedence:
    empty_strip > after_boop > window1 > other. empty_strip keys on the
    boolean `stripped_empty` attr the orchestrator sets on orch.recv, not
    on `outcome`.
    """
    spans = list(spans)
    stages = {s.stage for s in spans}
    if any(s.stage == "orch.recv" and (s.attrs or {}).get("stripped_empty") is True for s in spans):
        return "empty_strip"
    if "wake.capture_after_boop" in stages:
        return "after_boop"
    if "wake.capture" in stages:
        return "window1"
    return "other"


def _percentile(data: list[float], p: float) -> float:
    """Nearest-rank percentile -- same as latency-waterfall.py's _percentile."""
    sorted_data = sorted(data)
    rank = max(1, round(p / 100 * len(sorted_data)))
    return sorted_data[rank - 1]


def _wake_to_end_ms(spans: list[Any], end_stage: str) -> float | None:
    starts = [s.t_start_unix_ns for s in spans if s.stage in WAKE_STAGES]
    ends = [s.t_start_unix_ns + int(s.dur_ms) * 1_000_000 for s in spans if s.stage == end_stage]
    if not starts or not ends:
        return None
    return (max(ends) - min(starts)) / 1_000_000


def _per_path_latency(turn_records: list[Any], end_stage: str) -> dict:
    by_path: dict[str, list[float]] = {p: [] for p in DISPATCH_PATHS}
    missing = 0
    for rec in turn_records:
        ms = _wake_to_end_ms(rec.spans, end_stage)
        if ms is None:
            missing += 1
            continue
        by_path[dispatch_path(rec.spans)].append(ms)
    out: dict = {
        p: {
            "n": len(v),
            "p50": round(_percentile(v, 50)) if v else None,
            "p95": round(_percentile(v, 95)) if v else None,
        }
        for p, v in by_path.items()
    }
    out["missing"] = missing
    return out


def build_metrics(
    *,
    date: str,
    classifications: list[Classification],
    turn_records: list[Any],
    salvaged_count: int = 0,
    fuzzy_strip_count: int = 0,
    loki_truncated: bool = False,
    orphan_span_turn_ids: int = 0,
) -> dict:
    """Aggregate per-turn classifications into the daily metrics record.

    Shape (one JSON object, pushed as a single Loki log line):
        {date, turns, non_commands, unobserved, commands, successes,
         success_rate, failures, failure_buckets: {vad-bail: n, ...},
         salvaged_state_changes, fuzzy_wake_strips, loki_truncated,
         orphan_span_turn_ids,
         wake_to_confirm_ms: {window1|after_boop|empty_strip|other:
                              {n, p50, p95}, missing},
         wake_to_first_audio_ms: <same shape>}
    The two latency blocks are computed from `turn_records`
    (turns.TurnRecord), a required argument so a caller cannot silently
    push all-zero blocks with `missing: 0`: wake = earliest wake.capture/_after_boop start,
    end = latest orch.tts.confirm / resolver.mpv.first_playing end. A turn
    lacking either span is counted in `missing`, not dropped.
    `turns` counts every wake event, including `unobserved` ones (a clip
    but no spans shipped -- a Loki gap). `success_rate` is
    successes / commands (commands = turns - non_commands - unobserved),
    0.0 when there are no commands, so a quiet day never divides by zero.
    `orphan_span_turn_ids` counts turn_ids seen only on non-wake spans
    (propagation phantoms); they are not turns and not in `turns`.
    `loki_truncated` is True when the day's Loki query hit the
    query_range entry cap (see cli.fetch_day_lines) -- every other field
    in this record may then be an undercount, since the turn join was
    working from an incomplete day.
    """
    turns = len(classifications)
    non_commands = sum(1 for c in classifications if c.bucket == "non_command")
    successes = sum(1 for c in classifications if c.bucket == "success")
    unobserved = sum(1 for c in classifications if c.bucket == "unobserved")
    commands = turns - non_commands - unobserved
    failures = commands - successes

    buckets = {b: 0 for b in FAILURE_BUCKETS}
    for c in classifications:
        if c.bucket.startswith("failure:"):
            sub = c.bucket.split(":", 1)[1]
            buckets[sub] = buckets.get(sub, 0) + 1

    success_rate = round(successes / commands, 4) if commands else 0.0

    return {
        "date": date,
        "turns": turns,
        "non_commands": non_commands,
        "unobserved": unobserved,
        "commands": commands,
        "successes": successes,
        "failures": failures,
        "success_rate": success_rate,
        "failure_buckets": buckets,
        "salvaged_state_changes": salvaged_count,
        "fuzzy_wake_strips": fuzzy_strip_count,
        "loki_truncated": loki_truncated,
        "orphan_span_turn_ids": orphan_span_turn_ids,
        "wake_to_confirm_ms": _per_path_latency(turn_records, "orch.tts.confirm"),
        "wake_to_first_audio_ms": _per_path_latency(turn_records, "resolver.mpv.first_playing"),
    }
