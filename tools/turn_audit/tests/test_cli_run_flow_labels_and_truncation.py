"""End-to-end run_date / main wiring with every external edge faked at its
module boundary (NAS ssh transport, mlx_whisper, Loki HTTP): the single-date
flow order, backfill iteration, the backfill source label, the failure-line
tripwire next to an unchanged success line, and the truncated-query flag on
the pushed metrics line."""
import io
import json
import wave

import pytest

import classify
import cli
import loki_client
import nas_transport
import transcribe

DATE = "2026-07-24"
TID_CACHED = "11111111-1111-1111-1111-111111111111"
TID_FRESH = "22222222-2222-2222-2222-222222222222"
CLIP_CACHED = f"20260724T100000Z_{TID_CACHED}_c0.9000.wav"
CLIP_FRESH = f"20260724T110000Z_{TID_FRESH}_c0.9500.wav"


def _wav_bytes() -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(16000)
        w.writeframes(b"\x00\x00" * 1600)
    return buf.getvalue()


def _span_line(turn_id: str, stage: str, t_ns: int) -> str:
    return json.dumps({
        "schema": "radiobox.span/v1", "turn_id": turn_id, "component": "orchestrator",
        "stage": stage, "t_start_unix_ns": t_ns, "dur_ms": 5, "ok": True, "attrs": {},
    })


class _FakeLoki:
    """Stands in for loki_client.LokiClient: serves a fixed query_range
    result and records every pushed line (optionally failing some)."""

    def __init__(self, events, *, query_lines=None, fail_push=lambda labels: False):
        self.events = events
        self.query_lines = query_lines
        self.fail_push = fail_push
        self.pushes = []

    def query_range(self, query, *, start_ns, end_ns, limit=loki_client.MAX_QUERY_LIMIT):
        self.events.append(("loki_query", start_ns, end_ns))
        if self.query_lines is not None:
            return self.query_lines
        return [
            loki_client.LogLine(ts_ns=start_ns + 1, line=_span_line(TID_CACHED, "orch.recv", start_ns + 1), labels={}),
            loki_client.LogLine(ts_ns=start_ns + 2, line=_span_line(TID_FRESH, "orch.recv", start_ns + 2), labels={}),
        ]

    def push_line(self, line, *, labels, ts_ns=None):
        if self.fail_push(labels):
            raise RuntimeError("loki push refused")
        self.events.append(("loki_push", dict(labels)))
        self.pushes.append((line, dict(labels)))


@pytest.fixture
def edges(monkeypatch, tmp_path):
    """Fake NAS pull/push and mlx_whisper; record every edge call in order."""
    events = []
    failing_dates = set()

    def fake_pull_dir(*, remote_root, remote_subdir, local_dest, nas_host=nas_transport.DEFAULT_NAS_HOST):
        events.append(("nas_pull", remote_root, remote_subdir))
        date = remote_subdir.removeprefix("date=")
        if date in failing_dates:
            raise RuntimeError(f"ssh: NAS unreachable for {date}")
        day = local_dest / remote_subdir
        day.mkdir(parents=True, exist_ok=True)
        for name in (CLIP_CACHED, CLIP_FRESH):
            (day / name).write_bytes(_wav_bytes())

    def fake_push_files(*, local_dir, filenames, remote_root, remote_subdir, nas_host=nas_transport.DEFAULT_NAS_HOST):
        present = sorted(p.name for p in local_dir.iterdir() if p.is_file())
        events.append(("nas_push", remote_root, remote_subdir, sorted(filenames), present))

    def fake_mlx(path, *, model=transcribe.DEFAULT_MODEL):
        events.append(("transcribe", path.rsplit("/", 1)[-1]))
        return "play radio four"

    classified = []
    real_classify = classify.classify_turn

    def spy_classify(rec):
        classified.append((rec.turn_id, rec.span("orch.recv") is not None))
        events.append(("classify", rec.turn_id))
        return real_classify(rec)

    monkeypatch.setattr(nas_transport, "pull_dir", fake_pull_dir)
    monkeypatch.setattr(nas_transport, "push_files", fake_push_files)
    monkeypatch.setattr(transcribe, "_mlx_transcribe", fake_mlx)
    monkeypatch.setattr(classify, "classify_turn", spy_classify)
    monkeypatch.setattr(cli.shutil, "which", lambda name: f"/usr/bin/{name}")

    class Edges:
        pass

    e = Edges()
    e.events = events
    e.classified = classified
    e.failing_dates = failing_dates
    e.tmp = tmp_path
    return e


def _install_loki(monkeypatch, loki):
    monkeypatch.setattr(cli.loki_client, "LokiClient", lambda *a, **kw: loki)


def _common_args(tmp, *, cache=None):
    args = ["--clip-cache-root", str(tmp / "clips"), "--report-root", str(tmp / "reports")]
    if cache is not None:
        args += ["--transcripts-cache", str(cache)]
    return args


# spec: turn-audit/single-date-run
def test_single_date_run_pulls_transcribes_joins_classifies_reports_and_pushes_in_order(monkeypatch, edges):
    cache = edges.tmp / "transcripts.json"
    cache.write_text(json.dumps({CLIP_CACHED: "what's the weather"}))
    loki = _FakeLoki(edges.events)
    _install_loki(monkeypatch, loki)

    rc = cli.main(["--date", DATE] + _common_args(edges.tmp, cache=cache))

    assert rc == 0
    kinds = [ev[0] for ev in edges.events]
    assert kinds == [
        "nas_pull", "transcribe", "loki_query", "classify", "classify", "nas_push", "loki_push",
    ]
    # Pulls date=<date> wake clips from the NAS wake-clips root.
    assert edges.events[0] == ("nas_pull", nas_transport.WAKE_CLIPS_ROOT, f"date={DATE}")
    # Only the clip missing from the transcripts cache is transcribed.
    assert edges.events[1] == ("transcribe", CLIP_FRESH)
    assert set(json.loads(cache.read_text())) == {CLIP_CACHED, CLIP_FRESH}
    # Loki is queried for exactly that UTC day, and every turn_id is joined
    # to its span from that query before being classified.
    start_ns, end_ns = edges.events[2][1:]
    assert end_ns - start_ns == 86_400 * 10**9
    assert sorted(edges.classified) == [(TID_CACHED, True), (TID_FRESH, True)]
    # A dated report is written locally and both files go to the NAS.
    day_report = edges.tmp / "reports" / f"date={DATE}"
    assert (day_report / "turns.ndjson").is_file() and (day_report / "report.md").is_file()
    turn_ids = {json.loads(l)["turn_id"] for l in (day_report / "turns.ndjson").read_text().splitlines()}
    assert turn_ids == {TID_CACHED, TID_FRESH}
    nas_push = edges.events[5]
    assert nas_push[1:3] == (nas_transport.REPORTS_ROOT, f"date={DATE}")
    assert nas_push[3] == ["report.md", "turns.ndjson"]
    # Exactly one daily metrics line is pushed to Loki.
    assert len(loki.pushes) == 1
    line, labels = loki.pushes[0]
    assert labels == {"job": loki_client.METRICS_JOB_LABEL, "date": DATE}
    assert json.loads(line)["date"] == DATE

    # A second run of the same date finds the clip cache complete: no pull,
    # and nothing left to transcribe.
    edges.events.clear()
    assert cli.main(["--date", DATE] + _common_args(edges.tmp, cache=cache)) == 0
    kinds = [ev[0] for ev in edges.events]
    assert "nas_pull" not in kinds
    assert "transcribe" not in kinds
    assert kinds[0] == "loki_query"


# spec: turn-audit/backfill-run-recovers-a-gap-with-no-special-casing
def test_backfill_runs_the_single_date_flow_once_per_date_inclusive_in_order(monkeypatch, edges):
    calls = []
    real_run_date = cli.run_date

    def spy_run_date(date, **kwargs):
        calls.append(date)
        return real_run_date(date, **kwargs)

    monkeypatch.setattr(cli, "run_date", spy_run_date)
    loki = _FakeLoki(edges.events)
    _install_loki(monkeypatch, loki)

    rc = cli.main(["--backfill", "2026-07-20", "2026-07-24"] + _common_args(edges.tmp))

    assert rc == 0
    expected = ["2026-07-20", "2026-07-21", "2026-07-22", "2026-07-23", "2026-07-24"]
    assert calls == expected
    # Each date got the full single-date flow: its own pull and metrics line, in order.
    pulls = [ev[2] for ev in edges.events if ev[0] == "nas_pull"]
    assert pulls == [f"date={d}" for d in expected]
    assert [labels["date"] for _, labels in loki.pushes] == expected


# spec: turn-audit/backfill-runs-are-labelled-distinctly-from-nightly-runs
def test_backfill_source_label_is_added_to_the_pushed_metrics_line(monkeypatch, edges):
    loki = _FakeLoki(edges.events)
    _install_loki(monkeypatch, loki)

    rc = cli.main(["--backfill", DATE, DATE, "--source-label", "backfill"] + _common_args(edges.tmp))

    assert rc == 0
    assert len(loki.pushes) == 1
    _, labels = loki.pushes[0]
    assert labels == {"job": loki_client.METRICS_JOB_LABEL, "date": DATE, "source": "backfill"}

    # The nightly run (no --source-label) carries no source label.
    nightly = _FakeLoki(edges.events)
    _install_loki(monkeypatch, nightly)
    assert cli.main(["--date", DATE] + _common_args(edges.tmp)) == 0
    assert nightly.pushes[0][1] == {"job": loki_client.METRICS_JOB_LABEL, "date": DATE}


# spec: turn-audit/a-failed-date-is-visible-in-loki-not-only-on-stderr
def test_failed_date_pushes_a_failure_line_and_leaves_the_success_line_unchanged(monkeypatch, edges, capsys):
    ok_date, bad_date, last_date = "2026-07-20", "2026-07-21", "2026-07-22"

    # Baseline: the success line for ok_date from a run with no failures.
    solo = _FakeLoki(edges.events)
    _install_loki(monkeypatch, solo)
    assert cli.main(["--date", ok_date] + _common_args(edges.tmp / "solo")) == 0
    (solo_line, solo_labels), = solo.pushes

    edges.failing_dates.add(bad_date)
    loki = _FakeLoki(edges.events)
    _install_loki(monkeypatch, loki)
    rc = cli.main(["--backfill", ok_date, last_date] + _common_args(edges.tmp / "run"))

    assert rc == 1
    by_date = {labels["date"]: (line, labels) for line, labels in loki.pushes}
    assert set(by_date) == {ok_date, bad_date, last_date}
    fail_line, fail_labels = by_date[bad_date]
    assert fail_labels == {"job": loki_client.METRICS_JOB_LABEL, "date": bad_date, "status": "failed"}
    fail_body = json.loads(fail_line)
    assert fail_body["date"] == bad_date
    assert fail_body["ok"] is False
    assert "NAS unreachable" in fail_body["error"]
    # The successful date's daily line is byte-identical to the no-failure run.
    assert by_date[ok_date] == (solo_line, solo_labels)
    capsys.readouterr()

    # Now the failure-line push itself fails: the original error is still
    # reported, the exit code is the same, and the remaining date still runs.
    edges.events.clear()
    dead = _FakeLoki(edges.events, fail_push=lambda labels: labels.get("status") == "failed")
    _install_loki(monkeypatch, dead)
    rc = cli.main(["--backfill", ok_date, last_date] + _common_args(edges.tmp / "dead"))

    assert rc == 1
    err = capsys.readouterr().err
    assert f"ERROR date={bad_date} failed" in err
    assert "NAS unreachable" in err
    assert f"date(s) failed: {bad_date}" in err
    assert [labels["date"] for _, labels in dead.pushes] == [ok_date, last_date]


# spec: turn-audit/a-truncated-loki-query-is-flagged-not-silently-trusted
def test_truncated_loki_query_warns_and_flags_the_pushed_metrics_line(monkeypatch, edges, capsys):
    monkeypatch.setattr(loki_client, "MAX_QUERY_LIMIT", 4)
    capped = [
        loki_client.LogLine(ts_ns=1000 + i, line=f"irrelevant line {i}", labels={}) for i in range(4)
    ]
    loki = _FakeLoki(edges.events, query_lines=capped)
    _install_loki(monkeypatch, loki)

    assert cli.main(["--date", DATE] + _common_args(edges.tmp)) == 0

    err = capsys.readouterr().err
    assert f"WARNING loki query for date={DATE}" in err
    assert "truncated" in err
    (line, _), = loki.pushes
    assert json.loads(line)["loki_truncated"] is True

    # One line under the cap: no warning, flag false.
    under = _FakeLoki(edges.events, query_lines=capped[:3])
    _install_loki(monkeypatch, under)
    assert cli.main(["--date", DATE] + _common_args(edges.tmp / "under")) == 0
    assert "WARNING loki query" not in capsys.readouterr().err
    assert json.loads(under.pushes[0][0])["loki_truncated"] is False
