"""Emit the dated NDJSON + markdown report and push it to the NAS.

Privacy posture (per the issue): full reports, including transcripts of
household speech, stay off Grafana/Loki entirely -- only the daily
aggregate metrics line (metrics.py) goes there. Reports live as dated files
on the NAS (or locally, for a backfill run that hasn't been pushed yet),
same posture as the wake-clip corpus and span archive.
"""
from __future__ import annotations

import json
from pathlib import Path

import nas_transport
from classify import Classification
from turns import TurnRecord


def turn_ndjson_record(rec: TurnRecord, classification: Classification) -> dict:
    recv = rec.orch_recv
    router = rec.router or {}
    post_asr = rec.post_asr or {}
    return {
        "turn_id": rec.turn_id,
        "wake_confidence": rec.clip.confidence if rec.clip else None,
        "ground_truth": rec.ground_truth,
        "prod_raw_transcript": post_asr.get("raw_transcript"),
        "prod_stripped_transcript": post_asr.get("stripped_transcript"),
        "stripped_fuzzy": post_asr.get("stripped_fuzzy"),
        "route_path": (recv.attrs.get("route_path") if recv else None)
        or router.get("route_path"),
        "skill": (recv.attrs.get("skill") if recv else None) or router.get("skill"),
        "via": recv.attrs.get("via") if recv else None,
        "outcome": recv.attrs.get("outcome") if recv else None,
        "ok": recv.ok if recv else None,
        "bucket": classification.bucket,
        "reason": classification.reason,
    }


def write_ndjson(records: list[dict], dest: Path) -> None:
    dest.parent.mkdir(parents=True, exist_ok=True)
    with dest.open("w") as f:
        for rec in records:
            f.write(json.dumps(rec, sort_keys=True))
            f.write("\n")


def write_markdown(*, date: str, records: list[dict], metrics: dict, dest: Path) -> None:
    lines = [f"# Voice-turn audit — {date}", ""]
    lines.append(
        f"- {metrics['turns']} wake events -> {metrics['commands']} commands, "
        f"{metrics['non_commands']} non-commands"
        + (f", {metrics['unobserved']} unobserved (no logs shipped)." if metrics.get("unobserved") else ".")
    )
    lines.append(
        f"- {metrics['successes']} succeeded, {metrics['failures']} failed "
        f"(success rate {metrics['success_rate'] * 100:.1f}%)."
    )
    buckets = metrics["failure_buckets"]
    if metrics["failures"]:
        bucket_str = ", ".join(f"{k}={v}" for k, v in buckets.items() if v)
        lines.append(f"- Failure buckets: {bucket_str}")
    lines.append(
        f"- Salvaged state-changes: {metrics['salvaged_state_changes']}; "
        f"fuzzy wake-prefix strips: {metrics['fuzzy_wake_strips']}"
    )
    lines.append("")

    failures = [r for r in records if r["bucket"].startswith("failure:")]
    if failures:
        lines.append("## Failures")
        lines.append("")
        for r in failures:
            bucket = r["bucket"].split(":", 1)[1]
            lines.append(f"### `{r['turn_id']}` — {bucket}")
            lines.append("")
            lines.append(f"- ground truth: {r['ground_truth']!r}")
            if r["prod_raw_transcript"]:
                lines.append(f"- prod transcript: {r['prod_raw_transcript']!r}")
            lines.append(
                f"- route_path={r['route_path']} skill={r['skill']} "
                f"outcome={r['outcome']} ok={r['ok']}"
            )
            lines.append(f"- reason: {r['reason']}")
            lines.append("")

    unobserved = [r for r in records if r["bucket"] == "unobserved"]
    if unobserved:
        lines.append("## Unobserved")
        lines.append("")
        for r in unobserved:
            lines.append(f"- `{r['turn_id']}` — {r['ground_truth']!r} ({r['reason']})")
        lines.append("")

    lines.append("## Non-commands")
    lines.append("")
    non_commands = [r for r in records if r["bucket"] == "non_command"]
    if non_commands:
        for r in non_commands:
            lines.append(f"- `{r['turn_id']}` — {r['ground_truth']!r} ({r['reason']})")
    else:
        lines.append("(none)")
    lines.append("")

    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text("\n".join(lines) + "\n")


def write_report(
    *,
    date: str,
    records: list[dict],
    metrics: dict,
    local_dir: Path,
) -> tuple[Path, Path]:
    """Write both report files under `local_dir/date=<date>/` and return
    their paths (ndjson_path, markdown_path)."""
    day_dir = local_dir / f"date={date}"
    ndjson_path = day_dir / "turns.ndjson"
    markdown_path = day_dir / "report.md"
    write_ndjson(records, ndjson_path)
    write_markdown(date=date, records=records, metrics=metrics, dest=markdown_path)
    return ndjson_path, markdown_path


def push_report_to_nas(
    *,
    date: str,
    day_dir: Path,
    nas_host: str = nas_transport.DEFAULT_NAS_HOST,
) -> None:
    """tar-over-ssh push a report day-dir up to the NAS reports root."""
    filenames = [p.name for p in day_dir.iterdir() if p.is_file()]
    nas_transport.push_files(
        local_dir=day_dir,
        filenames=filenames,
        remote_root=nas_transport.REPORTS_ROOT,
        remote_subdir=f"date={date}",
        nas_host=nas_host,
    )
