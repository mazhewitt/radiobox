"""Build the one-line-per-day metrics JSON pushed to Loki."""
from __future__ import annotations

from classify import Classification

FAILURE_BUCKETS = [
    "vad-bail",
    "asr-divergence",
    "misroute",
    "skill-error",
    "tts-error",
]


def build_metrics(
    *,
    date: str,
    classifications: list[Classification],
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
         orphan_span_turn_ids}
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
    }
