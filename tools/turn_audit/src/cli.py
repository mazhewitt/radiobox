"""Nightly turn-audit CLI: pull clips, transcribe, join against Loki,
classify, write a dated report, and push the daily metrics line.

    radiobox-turn-audit --date 2026-07-24
    radiobox-turn-audit --backfill 2026-07-20 2026-07-24

Every step is idempotent: re-running a date re-pulls only missing clips
(clips.pull_day_clips no-ops if the local dir already has WAVs), reuses the
transcription cache, and re-derives the same classification from the same
span data, so a missed night (or five) can be backfilled without special
casing -- "unattended for a week; misses zero days" per the issue's
acceptance bar.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import sys
from pathlib import Path

import classify
import clips
import loki_client
import metrics as metrics_mod
import nas_transport
import report
import span_parse
import transcribe
import turns

DEFAULT_CLIP_CACHE_ROOT = Path.home() / ".cache" / "radiobox-turn-audit" / "clips"
DEFAULT_REPORT_ROOT = Path.home() / ".cache" / "radiobox-turn-audit" / "reports"


def _day_window_ns(date: str) -> tuple[int, int]:
    start = dt.datetime.strptime(date, "%Y-%m-%d").replace(tzinfo=dt.timezone.utc)
    end = start + dt.timedelta(days=1)
    return int(start.timestamp() * 1e9), int(end.timestamp() * 1e9)


def fetch_day_lines(
    loki: loki_client.LokiClient, date: str
) -> tuple[list[span_parse.Span], list[tuple[int, dict]], list[tuple[int, dict]], bool]:
    """Query Loki for every satellite + orchestrator journal line on `date`
    and split it into (spans, post_asr_lines, router_lines, truncated).

    `truncated` is True when the query returned exactly `MAX_QUERY_LIMIT`
    lines -- Loki's `limit` param silently truncates rather than erroring
    when there's more data than requested, so hitting it exactly means the
    day's join is working from incomplete data (turns near the end of the
    window may be missing spans/log lines) and callers must not silently
    trust the result.
    """
    start_ns, end_ns = _day_window_ns(date)
    # Loki's LogQL parser rejects a backslash-escaped `.` here (400 "invalid
    # char escape") even though it's valid RE2; an unescaped `.` (any-char)
    # still matches the literal dot in "...service" so it's used instead.
    # The `|~` line filter keeps this to only the lines the join actually
    # needs (spans + the two text log lines) -- without it a full day's
    # unfiltered journal for three units blows past Loki's
    # max_entries_limit_per_query (5000 on this instance).
    query = (
        '{job="systemd-journal", unit=~"radiobox-(orchestrator|wakeword|resolver).service"}'
        ' |~ "radiobox.span/v1|post-ASR transcript ready|turn routed"'
    )
    lines = loki.query_range(query, start_ns=start_ns, end_ns=end_ns, limit=loki_client.MAX_QUERY_LIMIT)

    truncated = len(lines) >= loki_client.MAX_QUERY_LIMIT
    if truncated:
        print(
            f"turn_audit: WARNING loki query for date={date} returned "
            f"{len(lines)} lines (== the {loki_client.MAX_QUERY_LIMIT}-line "
            "query_range cap) -- results for this date are likely "
            "truncated; the join and classification below may be missing "
            "turns near the end of the day",
            file=sys.stderr,
        )

    spans: list[span_parse.Span] = []
    post_asr_lines: list[tuple[int, dict]] = []
    router_lines: list[tuple[int, dict]] = []
    for ll in lines:
        s = span_parse.parse_span_line(ll.line)
        if s is not None:
            spans.append(s)
            continue
        pa = span_parse.parse_post_asr_line(ll.line)
        if pa is not None:
            post_asr_lines.append((ll.ts_ns, pa))
            continue
        rt = span_parse.parse_router_line(ll.line)
        if rt is not None:
            router_lines.append((ll.ts_ns, rt))
    return spans, post_asr_lines, router_lines, truncated


def run_date(
    date: str,
    *,
    clip_cache_root: Path,
    report_root: Path,
    transcripts_cache: Path | None,
    loki: loki_client.LokiClient,
    nas_host: str = nas_transport.DEFAULT_NAS_HOST,
    push_to_nas: bool = True,
    push_metrics: bool = True,
    source_label: str | None = None,
) -> dict:
    """Run the full audit for one date. Returns the metrics dict."""
    day_dir = clips.pull_day_clips(date=date, local_root=clip_cache_root, nas_host=nas_host)
    clip_infos = clips.list_clips(day_dir)

    ground_truth = transcribe.transcribe_clips(
        [c.path for c in clip_infos], cache_path=transcripts_cache
    )

    spans, post_asr_lines, router_lines, loki_truncated = fetch_day_lines(loki, date)

    records = turns.build_turn_records(
        clips=clip_infos,
        ground_truth=ground_truth,
        spans=spans,
        post_asr_lines=post_asr_lines,
        router_lines=router_lines,
    )

    classifications = []
    ndjson_records = []
    salvaged_count = 0
    fuzzy_count = 0
    for turn_id in sorted(records, key=lambda tid: records[tid].clip.ts if records[tid].clip else tid):
        rec = records[turn_id]
        c = classify.classify_turn(rec)
        classifications.append(c)
        ndjson_records.append(report.turn_ndjson_record(rec, c))

        intent_span = rec.span("voice.intent")
        if intent_span and intent_span.attrs.get("state_change.salvaged"):
            salvaged_count += 1
        post_asr = rec.post_asr or {}
        if str(post_asr.get("stripped_fuzzy", "")).lower() == "true":
            fuzzy_count += 1

    day_metrics = metrics_mod.build_metrics(
        date=date,
        classifications=classifications,
        salvaged_count=salvaged_count,
        fuzzy_strip_count=fuzzy_count,
        loki_truncated=loki_truncated,
    )

    ndjson_path, markdown_path = report.write_report(
        date=date, records=ndjson_records, metrics=day_metrics, local_dir=report_root
    )
    print(f"turn_audit: wrote {ndjson_path} and {markdown_path}", file=sys.stderr)

    if push_to_nas:
        report.push_report_to_nas(date=date, day_dir=ndjson_path.parent, nas_host=nas_host)
        print(f"turn_audit: pushed report to NAS date={date}", file=sys.stderr)

    if push_metrics:
        labels = {"job": loki_client.METRICS_JOB_LABEL, "date": date}
        if source_label:
            labels["source"] = source_label
        loki.push_line(json.dumps(day_metrics, sort_keys=True), labels=labels)
        print(f"turn_audit: pushed metrics line to Loki date={date}", file=sys.stderr)

    return day_metrics


def _date_range(start: str, end: str) -> list[str]:
    d0 = dt.datetime.strptime(start, "%Y-%m-%d").date()
    d1 = dt.datetime.strptime(end, "%Y-%m-%d").date()
    out = []
    d = d0
    while d <= d1:
        out.append(d.isoformat())
        d += dt.timedelta(days=1)
    return out


def build_arg_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Nightly voice-turn audit")
    p.add_argument("--date", help="single date to audit, YYYY-MM-DD")
    p.add_argument(
        "--backfill",
        nargs=2,
        metavar=("START", "END"),
        help="inclusive date range to backfill, YYYY-MM-DD YYYY-MM-DD",
    )
    p.add_argument(
        "--clip-cache-root", type=Path, default=DEFAULT_CLIP_CACHE_ROOT,
        help="local dir clips are pulled into (default: %(default)s)",
    )
    p.add_argument(
        "--report-root", type=Path, default=DEFAULT_REPORT_ROOT,
        help="local dir reports are written into before pushing (default: %(default)s)",
    )
    p.add_argument(
        "--transcripts-cache", type=Path, default=None,
        help="JSON file of filename->ground-truth-text to reuse/extend",
    )
    p.add_argument("--nas-host", default=nas_transport.DEFAULT_NAS_HOST)
    p.add_argument("--loki-url", default=loki_client.DEFAULT_LOKI_URL)
    p.add_argument("--no-push-nas", action="store_true", help="skip pushing the report to the NAS")
    p.add_argument("--no-push-metrics", action="store_true", help="skip pushing the Loki metrics line")
    p.add_argument(
        "--source-label", default=None,
        help='extra "source" label on the pushed metrics line (e.g. "backfill")',
    )
    return p


def run_dates(
    dates: list[str],
    *,
    clip_cache_root: Path,
    report_root: Path,
    transcripts_cache: Path | None,
    loki: loki_client.LokiClient,
    nas_host: str = nas_transport.DEFAULT_NAS_HOST,
    push_to_nas: bool = True,
    push_metrics: bool = True,
    source_label: str | None = None,
) -> list[str]:
    """Run every date in `dates`, one at a time. A failure on one date is
    logged and does NOT abort the remaining dates -- a multi-day backfill
    (or the nightly job catching up after several missed nights) should
    recover every date it can rather than stopping at the first bad one.
    Returns the list of dates that failed (empty if all succeeded)."""
    failed: list[str] = []
    for date in dates:
        try:
            run_date(
                date,
                clip_cache_root=clip_cache_root,
                report_root=report_root,
                transcripts_cache=transcripts_cache,
                loki=loki,
                nas_host=nas_host,
                push_to_nas=push_to_nas,
                push_metrics=push_metrics,
                source_label=source_label,
            )
        except Exception as exc:  # noqa: BLE001 -- one bad date must not sink the run
            print(f"turn_audit: ERROR date={date} failed: {exc}", file=sys.stderr)
            failed.append(date)
    return failed


def main(argv: list[str] | None = None) -> int:
    args = build_arg_parser().parse_args(argv)
    if not args.date and not args.backfill:
        print("turn_audit: one of --date or --backfill is required", file=sys.stderr)
        return 2

    dates = [args.date] if args.date else _date_range(*args.backfill)
    loki = loki_client.LokiClient(args.loki_url)

    failed = run_dates(
        dates,
        clip_cache_root=args.clip_cache_root,
        report_root=args.report_root,
        transcripts_cache=args.transcripts_cache,
        loki=loki,
        nas_host=args.nas_host,
        push_to_nas=not args.no_push_nas,
        push_metrics=not args.no_push_metrics,
        source_label=args.source_label,
    )

    if failed:
        print(
            f"turn_audit: {len(failed)}/{len(dates)} date(s) failed: {', '.join(failed)}",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
