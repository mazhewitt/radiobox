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


def test_run_dates_continues_past_a_failing_date(monkeypatch, tmp_path):
    calls = []

    def fake_run_date(date, **kwargs):
        calls.append(date)
        if date == "2026-07-21":
            raise RuntimeError("boom")
        return {"date": date}

    monkeypatch.setattr(cli, "run_date", fake_run_date)

    failed = cli.run_dates(
        ["2026-07-20", "2026-07-21", "2026-07-22"],
        clip_cache_root=tmp_path,
        report_root=tmp_path,
        transcripts_cache=None,
        loki=object(),
    )

    # All three dates were attempted despite the middle one raising.
    assert calls == ["2026-07-20", "2026-07-21", "2026-07-22"]
    assert failed == ["2026-07-21"]


def test_run_dates_all_succeed_returns_empty_failed_list(monkeypatch, tmp_path):
    monkeypatch.setattr(cli, "run_date", lambda date, **kw: {"date": date})
    failed = cli.run_dates(
        ["2026-07-20", "2026-07-21"],
        clip_cache_root=tmp_path,
        report_root=tmp_path,
        transcripts_cache=None,
        loki=object(),
    )
    assert failed == []


def test_main_returns_nonzero_and_summarizes_failed_dates(monkeypatch, tmp_path, capsys):
    def fake_run_date(date, **kwargs):
        if date == "2026-07-21":
            raise RuntimeError("boom")
        return {"date": date}

    monkeypatch.setattr(cli, "run_date", fake_run_date)
    monkeypatch.setattr(loki_client.LokiClient, "__init__", lambda self, *a, **kw: None)

    rc = cli.main([
        "--backfill", "2026-07-20", "2026-07-22",
        "--clip-cache-root", str(tmp_path),
        "--report-root", str(tmp_path),
    ])
    assert rc == 1
    err = capsys.readouterr().err
    assert "2026-07-21" in err
    assert "1/3" in err
