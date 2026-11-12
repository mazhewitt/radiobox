#!/usr/bin/env python3
"""Radiobox latency waterfall — offline span analyser.

Reads radiobox.span/v1 JSON lines from one or more log files (or stdin),
groups them by turn_id, and renders:

  1. A per-turn ASCII waterfall (rows = stages, bars = █ scaled to max stage).
  2. A summary table: stage | count | p50 ms | p95 ms | success_rate.
  3. A per-dispatch-path table: count, p50, p95 of wake → confirm audible.

Usage:
    python3 latency-waterfall.py [FILE ...] [-] [--top N] [--summary-only]
"""
from __future__ import annotations

import argparse
import json
import statistics
import sys
from collections import defaultdict
from typing import IO, Iterator

# ── canonical stage order for waterfall rows ──────────────────────────────────

STAGE_ORDER = [
    "wake.capture",
    "wake.dispatch",
    "orch.recv",
    "voice.intent",
    "orch.resolve",
    "orch.tts.confirm",
    "orch.tts.error",
    "resolver.tier1",
    "resolver.tier2",
    "resolver.tier3",
    "resolver.mpv.first_playing",
]


# ── JSONL parser ──────────────────────────────────────────────────────────────

def _extract_json(line: str) -> dict | None:
    """Try to parse a JSON object from a line.

    Handles pure-JSON lines (resolver/Pino) and lines where JSON is embedded
    after a prefix (Rust tracing via journalctl, e.g.
    ``May 06 … INFO radiobox.span: {...}``).
    """
    line = line.strip()
    # Fast path: line is pure JSON
    if line.startswith("{"):
        try:
            return json.loads(line)
        except json.JSONDecodeError:
            return None
    # Embedded JSON: find the first '{' and parse the rest
    idx = line.find("{")
    if idx == -1:
        return None
    try:
        return json.loads(line[idx:])
    except json.JSONDecodeError:
        return None


def _iter_spans(lines: Iterator[str]) -> Iterator[dict]:
    """Yield radiobox.span/v1 records from a line iterator, skipping noise."""
    for line in lines:
        if '"schema":"radiobox.span/v1"' not in line and '"schema": "radiobox.span/v1"' not in line:
            continue
        obj = _extract_json(line)
        if obj is None:
            print(f"[warn] malformed JSON span line skipped: {line[:120]!r}", file=sys.stderr)
            continue
        if isinstance(obj, dict) and obj.get("schema") == "radiobox.span/v1":
            yield obj


def read_spans_from(path_or_stdin: str) -> list[dict]:
    if path_or_stdin == "-":
        return list(_iter_spans(sys.stdin))
    with open(path_or_stdin) as fh:
        return list(_iter_spans(fh))


# ── grouping and headline numbers ─────────────────────────────────────────────

def group_by_turn(spans: list[dict]) -> dict[str, list[dict]]:
    groups: dict[str, list[dict]] = defaultdict(list)
    for s in spans:
        tid = s.get("turn_id", "")
        if tid:
            groups[tid].append(s)
    return groups


def _end_ns(span: dict) -> int:
    return int(span.get("t_start_unix_ns", 0)) + int(span.get("dur_ms", 0)) * 1_000_000


WAKE_STAGES = ("wake.capture", "wake.capture_after_boop")
DISPATCH_PATHS = ("window1", "after_boop", "empty_strip", "other")


def dispatch_path(spans: list[dict]) -> str:
    """Classify a turn's dispatch path from its existing spans.

    Duplicated in tools/turn_audit/src/metrics.py; both copies are pinned by
    scripts/fixtures/dispatch_path_vectors.json. Precedence:
    empty_strip > after_boop > window1 > other.
    """
    stages = {s.get("stage") for s in spans}
    if any(s.get("stage") == "orch.recv" and (s.get("attrs") or {}).get("stripped_empty") is True
           for s in spans):
        return "empty_strip"
    if "wake.capture_after_boop" in stages:
        return "after_boop"
    if "wake.capture" in stages:
        return "window1"
    return "other"


def headline_numbers(spans: list[dict]) -> dict[str, float | None]:
    """Return wake→confirm and wake→first_audio headline latencies in ms."""
    wake_start = None
    confirm_end = None
    first_audio_end = None

    for s in spans:
        stage = s.get("stage", "")
        t_ns = int(s.get("t_start_unix_ns", 0))
        if stage in WAKE_STAGES and (wake_start is None or t_ns < wake_start):
            wake_start = t_ns
        if stage == "orch.tts.confirm":
            e = _end_ns(s)
            if confirm_end is None or e > confirm_end:
                confirm_end = e
        if stage == "resolver.mpv.first_playing":
            e = _end_ns(s)
            if first_audio_end is None or e > first_audio_end:
                first_audio_end = e

    wake_to_confirm = (
        (confirm_end - wake_start) / 1_000_000
        if wake_start and confirm_end else None
    )
    wake_to_audio = (
        (first_audio_end - wake_start) / 1_000_000
        if wake_start and first_audio_end else None
    )
    return {"wake_to_confirm_ms": wake_to_confirm, "wake_to_first_audio_ms": wake_to_audio}


# ── waterfall renderer ────────────────────────────────────────────────────────

BAR_WIDTH = 40
BAR_CHAR = "█"
SKIP_CHAR = "░"


def _sort_key(span: dict) -> int:
    stage = span.get("stage", "")
    try:
        return STAGE_ORDER.index(stage)
    except ValueError:
        return len(STAGE_ORDER)


def render_waterfall(turn_id: str, spans: list[dict]) -> None:
    if not spans:
        return

    sorted_spans = sorted(spans, key=_sort_key)
    max_dur = max((int(s.get("dur_ms", 0)) for s in sorted_spans), default=1) or 1

    print(f"\nturn_id: {turn_id}")
    print(f"{'stage':<30}  {'dur_ms':>8}  {'ok':>4}  bar")
    print("-" * 80)

    for s in sorted_spans:
        stage = s.get("stage", "?")[:28]
        dur = int(s.get("dur_ms", 0))
        ok = s.get("ok", False)
        bar_len = max(1, round(dur / max_dur * BAR_WIDTH))
        bar = BAR_CHAR * bar_len if ok else SKIP_CHAR * bar_len
        ok_label = "ok" if ok else "ERR"
        print(f"  {stage:<28}  {dur:>8}  {ok_label:>4}  {bar}")

    nums = headline_numbers(spans)
    print()
    if nums["wake_to_confirm_ms"] is not None:
        print(f"  wake → confirm TTS audible : {nums['wake_to_confirm_ms']:.0f} ms")
    if nums["wake_to_first_audio_ms"] is not None:
        print(f"  wake → first audio byte    : {nums['wake_to_first_audio_ms']:.0f} ms")
    print()


# ── summary table ─────────────────────────────────────────────────────────────

def _percentile(data: list[float], p: float) -> float:
    """Nearest-rank percentile (inclusive)."""
    if not data:
        return 0.0
    sorted_data = sorted(data)
    n = len(sorted_data)
    rank = max(1, round(p / 100 * n))
    return sorted_data[rank - 1]


def path_summary(groups: dict[str, list[dict]]) -> dict:
    """Per-path count/p50/p95 of wake → confirm; turns lacking the spans → missing."""
    by_path: dict[str, list[float]] = {p: [] for p in DISPATCH_PATHS}
    missing = 0
    for spans in groups.values():
        ms = headline_numbers(spans)["wake_to_confirm_ms"]
        if ms is None:
            missing += 1
            continue
        by_path[dispatch_path(spans)].append(ms)
    out: dict = {
        p: {"n": len(v), "p50": _percentile(v, 50) if v else None,
            "p95": _percentile(v, 95) if v else None}
        for p, v in by_path.items()
    }
    out["missing"] = missing
    return out


def render_path_summary(groups: dict[str, list[dict]]) -> None:
    summary = path_summary(groups)
    print("── wake → confirm by dispatch path ─────────────────────────────────────────")
    print(f"{'path':<32}  {'count':>6}  {'p50 ms':>8}  {'p95 ms':>8}")
    print("-" * 62)
    for p in DISPATCH_PATHS:
        row = summary[p]
        if row["n"]:
            print(f"  {p:<30}  {row['n']:>6}  {row['p50']:>8.0f}  {row['p95']:>8.0f}")
        else:
            print(f"  {p:<30}  {0:>6}  {'-':>8}  {'-':>8}")
    print(f"  {'(missing spans)':<30}  {summary['missing']:>6}")
    print()


def render_summary(all_spans: list[dict]) -> None:
    stage_dur: dict[str, list[float]] = defaultdict(list)
    stage_ok: dict[str, list[bool]] = defaultdict(list)

    for s in all_spans:
        stage = s.get("stage", "?")
        stage_dur[stage].append(float(s.get("dur_ms", 0)))
        stage_ok[stage].append(bool(s.get("ok", False)))

    all_stages = sorted(stage_dur.keys(), key=lambda st: (
        STAGE_ORDER.index(st) if st in STAGE_ORDER else len(STAGE_ORDER),
        st,
    ))

    print("\n── Summary ─────────────────────────────────────────────────────────────────")
    print(f"{'stage':<32}  {'count':>6}  {'p50 ms':>8}  {'p95 ms':>8}  {'success':>8}")
    print("-" * 72)
    for stage in all_stages:
        durs = stage_dur[stage]
        oks = stage_ok[stage]
        count = len(durs)
        p50 = _percentile(durs, 50)
        p95 = _percentile(durs, 95)
        success = sum(oks) / count if count else 0.0
        print(f"  {stage:<30}  {count:>6}  {p50:>8.0f}  {p95:>8.0f}  {success:>7.0%}")
    print()


# ── main ──────────────────────────────────────────────────────────────────────

def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("files", nargs="*", default=["-"], metavar="FILE",
                        help="log files to read, or - for stdin (default: stdin)")
    parser.add_argument("--top", type=int, default=0,
                        help="show only the most recent N turns (0 = all)")
    parser.add_argument("--summary-only", action="store_true",
                        help="skip per-turn waterfalls; show summary table only")
    args = parser.parse_args()

    all_spans: list[dict] = []
    for path in args.files:
        try:
            all_spans.extend(read_spans_from(path))
        except OSError as exc:
            print(f"[error] cannot read {path!r}: {exc}", file=sys.stderr)
            return 1

    if not all_spans:
        print("[warn] no radiobox.span/v1 lines found in input", file=sys.stderr)
        return 0

    groups = group_by_turn(all_spans)

    # Order turns by the earliest t_start_unix_ns in the group
    def _turn_start(tid: str) -> int:
        return min(int(s.get("t_start_unix_ns", 0)) for s in groups[tid])

    ordered_turns = sorted(groups.keys(), key=_turn_start)
    if args.top:
        ordered_turns = ordered_turns[-args.top:]

    if not args.summary_only:
        for tid in ordered_turns:
            render_waterfall(tid, groups[tid])

    render_summary(all_spans)
    render_path_summary(groups)
    return 0


if __name__ == "__main__":
    sys.exit(main())
