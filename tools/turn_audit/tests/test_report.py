import json
from pathlib import Path

from classify import Classification
from metrics import build_metrics
from report import turn_ndjson_record, write_markdown, write_ndjson, write_report
from span_parse import Span
from turns import TurnRecord


def _record_with_recv():
    rec = TurnRecord(turn_id="t1")
    rec.ground_truth = "resume."
    rec.spans = [
        Span(
            schema="radiobox.span/v1", turn_id="t1", component="orchestrator",
            stage="orch.recv", t_start_unix_ns=1, dur_ms=1, ok=False,
            attrs={"skill": "spotify", "outcome": "unknown_entity", "route_path": "regex"},
        )
    ]
    rec.post_asr = {"raw_transcript": "my job is resume.", "stripped_transcript": "is resume."}
    return rec


def test_turn_ndjson_record_shape():
    rec = _record_with_recv()
    classification = Classification("failure:skill-error", "outcome=unknown_entity")
    out = turn_ndjson_record(rec, classification)
    assert out["turn_id"] == "t1"
    assert out["ground_truth"] == "resume."
    assert out["skill"] == "spotify"
    assert out["outcome"] == "unknown_entity"
    assert out["ok"] is False
    assert out["bucket"] == "failure:skill-error"
    assert out["reason"] == "outcome=unknown_entity"


def test_write_ndjson_one_line_per_record(tmp_path):
    records = [
        {"turn_id": "a", "bucket": "success"},
        {"turn_id": "b", "bucket": "non_command"},
    ]
    dest = tmp_path / "turns.ndjson"
    write_ndjson(records, dest)
    lines = dest.read_text().strip().split("\n")
    assert len(lines) == 2
    assert json.loads(lines[0])["turn_id"] == "a"
    assert json.loads(lines[1])["turn_id"] == "b"


def test_write_markdown_includes_failures_and_summary(tmp_path):
    records = [
        {
            "turn_id": "t1", "bucket": "failure:vad-bail", "reason": "vad bail",
            "ground_truth": "this regime.", "prod_raw_transcript": None,
            "route_path": None, "skill": None, "outcome": None, "ok": None,
        },
        {
            "turn_id": "t2", "bucket": "non_command", "reason": "courtesy phrase",
            "ground_truth": "Thank you.", "prod_raw_transcript": None,
            "route_path": None, "skill": None, "outcome": None, "ok": None,
        },
    ]
    m = build_metrics(
        date="2026-07-24",
        classifications=[Classification("failure:vad-bail", "r"), Classification("non_command", "r")],
        turn_records=[],
    )
    dest = tmp_path / "report.md"
    write_markdown(date="2026-07-24", records=records, metrics=m, dest=dest)
    text = dest.read_text()
    assert "2026-07-24" in text
    assert "t1" in text
    assert "vad-bail" in text
    assert "Thank you." in text


def test_write_report_creates_dated_subdir(tmp_path):
    records = [
        {
            "turn_id": "t1", "bucket": "success", "reason": "ok",
            "ground_truth": "play radio 4", "prod_raw_transcript": "play radio 4",
            "route_path": "regex", "skill": "bbc", "outcome": None, "ok": True,
        },
    ]
    m = build_metrics(date="2026-07-24", classifications=[Classification("success", "r")], turn_records=[])
    ndjson_path, markdown_path = write_report(
        date="2026-07-24", records=records, metrics=m, local_dir=tmp_path
    )
    assert ndjson_path == tmp_path / "date=2026-07-24" / "turns.ndjson"
    assert markdown_path == tmp_path / "date=2026-07-24" / "report.md"
    assert ndjson_path.is_file()
    assert markdown_path.is_file()


def test_write_markdown_lists_unobserved_turns(tmp_path):
    records = [
        {
            "turn_id": "gap1", "bucket": "unobserved", "reason": "no logs shipped for this turn (Loki gap)",
            "ground_truth": "play radio four", "prod_raw_transcript": None,
            "route_path": None, "skill": None, "outcome": None, "ok": None,
        },
    ]
    m = build_metrics(
        date="2026-09-06",
        classifications=[Classification("unobserved", "no logs shipped for this turn (Loki gap)")],
        turn_records=[],
    )
    dest = tmp_path / "report.md"
    write_markdown(date="2026-09-06", records=records, metrics=m, dest=dest)
    text = dest.read_text()
    assert "## Unobserved" in text
    assert "- `gap1` — 'play radio four' (no logs shipped for this turn (Loki gap))" in text
    assert "1 unobserved" in text


def test_write_markdown_omits_unobserved_section_when_none(tmp_path):
    m = build_metrics(date="2026-07-24", classifications=[Classification("success", "r")], turn_records=[])
    dest = tmp_path / "report.md"
    write_markdown(date="2026-07-24", records=[], metrics=m, dest=dest)
    assert "nobserved" not in dest.read_text()
