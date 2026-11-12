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
import shutil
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

# External binaries the run needs but this package does not install, mapped
# to what needs them. ffmpeg is a *transitive* requirement: nothing here
# calls it, but mlx_whisper decodes every clip by shelling out to it, so a
# Studio without ffmpeg fails eight nights running with a bare
# "[Errno 2] No such file or directory: 'ffmpeg'" raised from deep inside
# transcribe_clips -- with no hint of which tool wanted it or why. Checking
# up front turns that into a named error before any date is touched.
REQUIRED_BINARIES = {
    "ffmpeg": "mlx-whisper shells out to it to decode each wake clip before transcribing",
}

# Exit code for an unusable environment (missing binary). Deliberately its
# own value: 1 is "some date failed", 2 is "you invoked me wrong", and this
# is neither — the host cannot run an audit at all. launchd only records
# zero-vs-nonzero, but an operator reading `last exit code` should be able
# to tell a bad command line from a missing dependency without opening a log.
EXIT_PREFLIGHT_FAILED = 3


class MissingBinaryError(RuntimeError):
    """A binary listed in REQUIRED_BINARIES is not on PATH."""


def preflight_binaries(required: dict[str, str] | None = None, *, which=None) -> None:
    """Raise MissingBinaryError naming every unresolvable external binary
    (and what needs it). `which` is injectable for tests."""
    required = REQUIRED_BINARIES if required is None else required
    lookup = which or shutil.which
    missing = [(name, why) for name, why in required.items() if not lookup(name)]
    if not missing:
        return
    detail = "; ".join(f"{name} (needed because {why})" for name, why in missing)
    raise MissingBinaryError(
        f"required external binary not found on PATH: {detail}. "
        "Install it on this host (the Mac Studio installs it via the "
        "macstudio_turn_audit Ansible role) and re-run."
    )


def push_failure_line(
    loki: loki_client.LokiClient,
    *,
    date: str,
    error: str,
    stage: str,
    source_label: str | None = None,
) -> None:
    """Best-effort: push a failure record to the same Loki stream the daily
    metrics line uses, so `{job="radiobox-turn-audit"}` can tell "ran and
    found nothing" from "never ran at all".

    Deliberately swallows its own errors: this is a tripwire, and a
    tripwire that can turn a date failure into a *different* failure (or
    hide the real one) is worse than no tripwire. The caller's original
    exception, stderr line, failed-date list and exit code are unaffected.
    """
    try:
        labels = {"job": loki_client.METRICS_JOB_LABEL, "date": date, "status": "failed"}
        if source_label:
            labels["source"] = source_label
        body = {"date": date, "ok": False, "stage": stage, "error": error}
        loki.push_line(json.dumps(body, sort_keys=True), labels=labels)
    except Exception as exc:  # noqa: BLE001 -- see docstring: never mask the real failure
        print(
            f"turn_audit: WARNING could not push failure line to Loki date={date}: {exc}",
            file=sys.stderr,
        )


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
    day's join is working from incomplete data and callers must not
    silently trust the result. The query uses Loki's default
    `direction=backward` (newest first), so on truncation it is turns near
    the START of the day that may be missing spans/log lines.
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
            "turns near the start of the day (loki returns newest first)",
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
        orphan_span_turn_ids=len(turns.orphan_span_turn_ids(clips=clip_infos, spans=spans)),
        turn_records=list(records.values()),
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
            if push_metrics:
                push_failure_line(
                    loki, date=date, error=str(exc), stage="run_date", source_label=source_label
                )
    return failed


def main(argv: list[str] | None = None) -> int:
    args = build_arg_parser().parse_args(argv)
    if not args.date and not args.backfill:
        print("turn_audit: one of --date or --backfill is required", file=sys.stderr)
        return 2

    dates = [args.date] if args.date else _date_range(*args.backfill)
    loki = loki_client.LokiClient(args.loki_url)

    # Before any date: a missing external binary would otherwise surface as
    # an Errno 2 from inside the first transcode. Emit a failure line per
    # requested date too -- a preflight abort happens before run_dates, so
    # without this the tripwire stream would stay completely silent, which
    # is precisely how the missing-ffmpeg outage went unnoticed for eight
    # nights.
    try:
        preflight_binaries()
    except MissingBinaryError as exc:
        print(f"turn_audit: ERROR preflight failed: {exc}", file=sys.stderr)
        if not args.no_push_metrics:
            for date in dates:
                push_failure_line(
                    loki,
                    date=date,
                    error=str(exc),
                    stage="preflight",
                    source_label=args.source_label,
                )
        return EXIT_PREFLIGHT_FAILED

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
