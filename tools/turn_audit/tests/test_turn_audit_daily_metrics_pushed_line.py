"""The daily metrics line run_date pushes to Loki: its shape for a known
day, and that no per-turn free text (ground truth, prod transcripts)
leaks into it. Drives cli.run_date end to end with the NAS, ASR and Loki
seams stubbed, and inspects the exact line handed to push_line."""
import json
from pathlib import Path

import cli
from classify import Classification
from clips import ClipInfo
from turns import TurnRecord

GROUND_TRUTH_MARKER = "play the archers omnibus please"
RAW_TRANSCRIPT_MARKER = "hey jarvis play the archers omnibus"
STRIPPED_TRANSCRIPT_MARKER = "the archers omnibus"

# 30 turns: 6 non-commands, 14 successes, 10 failures
# (4 vad-bail, 3 misroute, 3 skill-error).
DAY_BUCKETS = (
    ["non_command"] * 6
    + ["success"] * 14
    + ["failure:vad-bail"] * 4
    + ["failure:misroute"] * 3
    + ["failure:skill-error"] * 3
)


class _RecordingLoki:
    def __init__(self):
        self.pushes: list[tuple[str, dict]] = []

    def push_line(self, line, *, labels, ts_ns=None):
        self.pushes.append((line, dict(labels)))


def _run_day(monkeypatch, tmp_path: Path) -> tuple[str, Path]:
    records = {}
    bucket_by_turn = {}
    for i, bucket in enumerate(DAY_BUCKETS):
        turn_id = f"t{i:02d}"
        records[turn_id] = TurnRecord(
            turn_id=turn_id,
            clip=ClipInfo(path=tmp_path / f"{turn_id}.wav", turn_id=turn_id, ts=f"20260724T0600{i:02d}Z", confidence=0.9),
            ground_truth=f"{GROUND_TRUTH_MARKER} {turn_id}",
            post_asr={
                "raw_transcript": RAW_TRANSCRIPT_MARKER,
                "stripped_transcript": STRIPPED_TRANSCRIPT_MARKER,
            },
        )
        bucket_by_turn[turn_id] = bucket

    monkeypatch.setattr(cli.clips, "pull_day_clips", lambda **kw: tmp_path)
    monkeypatch.setattr(cli.clips, "list_clips", lambda d: [r.clip for r in records.values()])
    monkeypatch.setattr(cli.transcribe, "transcribe_clips", lambda paths, cache_path=None: {})
    monkeypatch.setattr(cli, "fetch_day_lines", lambda loki, date: ([], [], [], False))
    monkeypatch.setattr(cli.turns, "build_turn_records", lambda **kw: records)
    monkeypatch.setattr(
        cli.classify, "classify_turn", lambda rec: Classification(bucket_by_turn[rec.turn_id], "fixture")
    )

    loki = _RecordingLoki()
    report_root = tmp_path / "reports"
    cli.run_date(
        "2026-07-24",
        clip_cache_root=tmp_path / "clips",
        report_root=report_root,
        transcripts_cache=None,
        loki=loki,
        push_to_nas=False,
        push_metrics=True,
    )
    assert len(loki.pushes) == 1
    line, labels = loki.pushes[0]
    assert labels["job"] == cli.loki_client.METRICS_JOB_LABEL
    return line, report_root


# spec: turn-audit/daily-metrics-line-shape
def test_pushed_daily_metrics_line_has_the_thirty_turn_shape(monkeypatch, tmp_path):
    line, _ = _run_day(monkeypatch, tmp_path)
    body = json.loads(line)
    assert body["turns"] == 30
    assert body["non_commands"] == 6
    assert body["commands"] == 24
    assert body["successes"] == 14
    assert body["failures"] == 10
    assert body["success_rate"] == 0.5833
    assert body["failure_buckets"] == {
        "vad-bail": 4, "misroute": 3, "skill-error": 3, "asr-divergence": 0, "tts-error": 0,
    }


def _all_keys_and_strings(value, keys, strings):
    if isinstance(value, dict):
        for k, v in value.items():
            keys.add(k)
            _all_keys_and_strings(v, keys, strings)
    elif isinstance(value, list):
        for v in value:
            _all_keys_and_strings(v, keys, strings)
    elif isinstance(value, str):
        strings.append(value)


# spec: turn-audit/no-transcript-text-reaches-the-loki-metrics-stream
def test_pushed_daily_metrics_line_carries_no_transcript_text(monkeypatch, tmp_path):
    line, report_root = _run_day(monkeypatch, tmp_path)
    # Control: the same run does write the free text to the per-turn
    # report, so its absence from the Loki line is a real filter.
    ndjson = "".join(p.read_text() for p in report_root.rglob("*.ndjson"))
    assert GROUND_TRUTH_MARKER in ndjson

    for marker in (GROUND_TRUTH_MARKER, RAW_TRANSCRIPT_MARKER, STRIPPED_TRANSCRIPT_MARKER):
        assert marker not in line

    keys: set[str] = set()
    strings: list[str] = []
    _all_keys_and_strings(json.loads(line), keys, strings)
    assert "ground_truth" not in keys
    assert "raw_transcript" not in keys
    assert not any("transcript" in k for k in keys)
    # Only aggregate values: the sole string field is the date itself.
    assert strings == ["2026-07-24"]
