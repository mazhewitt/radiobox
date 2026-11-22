import json

import cli
import loki_client


class _FakeResp:
    def __init__(self, json_body):
        self._json = json_body

    def raise_for_status(self):
        pass

    def json(self):
        return self._json


class _FakeSession:
    """Returns `n_lines` bare non-span, non-matching lines from a single
    query_range call -- enough to exercise fetch_day_lines' truncation
    check without needing real span/log line parsing to succeed."""

    def __init__(self, n_lines: int):
        self.n_lines = n_lines

    def get(self, url, params=None, timeout=None):
        values = [[str(1000 + i), f"irrelevant line {i}"] for i in range(self.n_lines)]
        return _FakeResp(
            {"data": {"result": [{"stream": {"unit": "radiobox-orchestrator.service"}, "values": values}]}}
        )

    def post(self, url, json=None, timeout=None):
        return _FakeResp({})


def test_fetch_day_lines_not_truncated_below_limit():
    session = _FakeSession(n_lines=10)
    loki = loki_client.LokiClient("http://loki.example:3100", session=session)
    spans, post_asr, router, truncated = cli.fetch_day_lines(loki, "2026-07-24")
    assert truncated is False


def test_fetch_day_lines_truncated_at_limit(monkeypatch, capsys):
    monkeypatch.setattr(loki_client, "MAX_QUERY_LIMIT", 10)
    session = _FakeSession(n_lines=10)
    loki = loki_client.LokiClient("http://loki.example:3100", session=session)
    spans, post_asr, router, truncated = cli.fetch_day_lines(loki, "2026-07-24")
    assert truncated is True
    err = capsys.readouterr().err
    assert "WARNING" in err
    assert "truncated" in err.lower()


# spec: turn-audit/a-failing-date-does-not-abort-the-rest-of-a-backfill
def test_run_dates_continues_past_a_failing_date(monkeypatch, tmp_path):
    calls = []

    def fake_run_date(date, **kwargs):
        calls.append(date)
        if date == "2026-07-21":
            raise RuntimeError("boom")
        return {"date": date}

    monkeypatch.setattr(cli, "run_date", fake_run_date)

    # A RecordingLoki, not object(): run_dates now pushes a failure line on
    # the failing date, and object() has no push_line -- the call would be
    # swallowed by push_failure_line's best-effort guard, leaving this test
    # silently dependent on that swallow instead of on what it names.
    loki = _RecordingLoki()
    failed = cli.run_dates(
        ["2026-07-20", "2026-07-21", "2026-07-22"],
        clip_cache_root=tmp_path,
        report_root=tmp_path,
        transcripts_cache=None,
        loki=loki,
    )

    # All three dates were attempted despite the middle one raising.
    assert calls == ["2026-07-20", "2026-07-21", "2026-07-22"]
    assert failed == ["2026-07-21"]


def test_run_dates_all_succeed_returns_empty_failed_list(monkeypatch, tmp_path):
    monkeypatch.setattr(cli, "run_date", lambda date, **kw: {"date": date})
    loki = _RecordingLoki()
    failed = cli.run_dates(
        ["2026-07-20", "2026-07-21"],
        clip_cache_root=tmp_path,
        report_root=tmp_path,
        transcripts_cache=None,
        loki=loki,
    )
    assert failed == []
    # No date failed, so no failure line should have been pushed at all.
    assert loki.pushes == []


# spec: turn-audit/a-failing-date-does-not-abort-the-rest-of-a-backfill
def test_main_returns_nonzero_and_summarizes_failed_dates(monkeypatch, tmp_path, capsys):
    def fake_run_date(date, **kwargs):
        if date == "2026-07-21":
            raise RuntimeError("boom")
        return {"date": date}

    monkeypatch.setattr(cli, "run_date", fake_run_date)
    monkeypatch.setattr(loki_client.LokiClient, "__init__", lambda self, *a, **kw: None)
    # The stubbed __init__ leaves no _session, so a real push_line would raise
    # and be swallowed. Record instead, and assert on it: the failing date must
    # reach Loki, and the two that succeeded must not produce failure lines.
    pushed: list[dict] = []
    monkeypatch.setattr(
        loki_client.LokiClient,
        "push_line",
        lambda self, line, *, labels, ts_ns=None: pushed.append(dict(labels)),
    )

    rc = cli.main([
        "--backfill", "2026-07-20", "2026-07-22",
        "--clip-cache-root", str(tmp_path),
        "--report-root", str(tmp_path),
    ])
    assert rc == 1
    err = capsys.readouterr().err
    assert "2026-07-21" in err
    assert "1/3" in err
    failure_dates = [l["date"] for l in pushed if l.get("status") == "failed"]
    assert failure_dates == ["2026-07-21"]


class _RecordingLoki:
    """Captures push_line calls so a test can assert on what reached Loki.

    Stores a deep-ish copy of `labels` -- the caller builds that dict
    fresh per push, but copying here means a test can never be fooled by
    later mutation of a shared dict."""

    def __init__(self, fail: bool = False):
        self.pushes: list[tuple[str, dict]] = []
        self.fail = fail

    def push_line(self, line, *, labels, ts_ns=None):
        if self.fail:
            raise RuntimeError("loki unreachable")
        self.pushes.append((line, dict(labels)))


# --- B. preflight on external binaries ------------------------------------

# spec: turn-audit/missing-external-binary-aborts-before-any-date-is-attempted
def test_preflight_binaries_names_the_missing_binary_and_its_purpose():
    missing = cli.MissingBinaryError
    try:
        cli.preflight_binaries(which=lambda name: None)
    except missing as exc:
        msg = str(exc)
    else:
        raise AssertionError("preflight_binaries did not raise for a missing binary")
    assert "ffmpeg" in msg
    # The whole point of the preflight: say what needs it, so the operator
    # isn't left with a bare Errno 2 from inside a transcode call.
    assert "mlx-whisper" in msg or "transcrib" in msg


def test_preflight_binaries_passes_when_every_binary_resolves():
    cli.preflight_binaries(which=lambda name: f"/opt/homebrew/bin/{name}")


# spec: turn-audit/missing-external-binary-aborts-before-any-date-is-attempted
def test_main_fails_before_any_date_when_a_binary_is_missing(monkeypatch, tmp_path, capsys):
    calls = []
    monkeypatch.setattr(cli, "run_date", lambda date, **kw: calls.append(date))
    monkeypatch.setattr(cli.shutil, "which", lambda name: None)
    loki = _RecordingLoki()
    monkeypatch.setattr(cli.loki_client, "LokiClient", lambda *a, **kw: loki)

    rc = cli.main([
        "--date", "2026-08-01",
        "--clip-cache-root", str(tmp_path),
        "--report-root", str(tmp_path),
    ])

    # Its OWN exit code, not 1 ("a date failed") and not 2 ("bad invocation") —
    # an operator reading launchd's `last exit code` can tell a missing
    # dependency from a typo without opening a log.
    assert rc == cli.EXIT_PREFLIGHT_FAILED
    assert rc not in (0, 1, 2)
    assert calls == []  # failed up front, not from deep inside a transcode
    err = capsys.readouterr().err
    assert "ffmpeg" in err
    # ...and the tripwire must be able to see that the run happened at all,
    # otherwise this exact outage is invisible again.
    assert len(loki.pushes) == 1
    line, labels = loki.pushes[0]
    assert labels["job"] == loki_client.METRICS_JOB_LABEL
    assert labels["date"] == "2026-08-01"
    body = json.loads(line)
    assert body["ok"] is False
    assert body["stage"] == "preflight"
    assert "ffmpeg" in body["error"]


# --- C. Loki failure line -------------------------------------------------

def test_run_dates_pushes_a_failure_line_for_a_failed_date(monkeypatch, tmp_path):
    def fake_run_date(date, **kwargs):
        raise RuntimeError("boom")

    monkeypatch.setattr(cli, "run_date", fake_run_date)
    loki = _RecordingLoki()

    failed = cli.run_dates(
        ["2026-07-21"],
        clip_cache_root=tmp_path,
        report_root=tmp_path,
        transcripts_cache=None,
        loki=loki,
    )

    assert failed == ["2026-07-21"]
    assert len(loki.pushes) == 1
    line, labels = loki.pushes[0]
    # Same label scheme as the success line, so {job="radiobox-turn-audit"}
    # picks it up without a query change.
    assert labels["job"] == loki_client.METRICS_JOB_LABEL
    assert labels["date"] == "2026-07-21"
    body = json.loads(line)
    assert body["date"] == "2026-07-21"
    assert body["ok"] is False
    assert "boom" in body["error"]


def test_failure_line_push_error_does_not_mask_the_original_failure(monkeypatch, tmp_path, capsys):
    monkeypatch.setattr(cli, "run_date", lambda date, **kw: (_ for _ in ()).throw(RuntimeError("boom")))
    loki = _RecordingLoki(fail=True)

    failed = cli.run_dates(
        ["2026-07-21", "2026-07-22"],
        clip_cache_root=tmp_path,
        report_root=tmp_path,
        transcripts_cache=None,
        loki=loki,
    )

    # Best-effort: a dead Loki must not swallow the run, change which dates
    # are reported failed, or stop the remaining dates being attempted.
    assert failed == ["2026-07-21", "2026-07-22"]
    err = capsys.readouterr().err
    assert "boom" in err
    assert "date=2026-07-21" in err


def test_no_failure_line_pushed_when_metrics_push_is_disabled(monkeypatch, tmp_path):
    monkeypatch.setattr(cli, "run_date", lambda date, **kw: (_ for _ in ()).throw(RuntimeError("boom")))
    loki = _RecordingLoki()

    cli.run_dates(
        ["2026-07-21"],
        clip_cache_root=tmp_path,
        report_root=tmp_path,
        transcripts_cache=None,
        loki=loki,
        push_metrics=False,
    )

    assert loki.pushes == []
