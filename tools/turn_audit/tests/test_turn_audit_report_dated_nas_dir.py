"""A completed date's audit leaves turns.ndjson + report.md under
<report_root>/date=<date>/ locally and pushes both to the NAS reports root
under date=<date>/.

The NAS side is observed by intercepting the ssh leg of the tar-over-ssh
push: the remote command is recorded, then run locally with the NAS reports
root rewritten to a temp dir, so the pushed tree can be inspected.
"""
import subprocess

import cli
import clips
import nas_transport
import transcribe

NAS_REPORTS_ROOT = "/volume1/docker/radiobox-logs/turn-audit-reports"


# spec: turn-audit/report-files-land-under-a-dated-nas-directory
def test_completed_audit_writes_dated_report_and_pushes_it_to_dated_nas_dir(monkeypatch, tmp_path):
    date = "2026-07-24"
    report_root = tmp_path / "reports"
    fake_nas = tmp_path / "nas"
    clip_day = tmp_path / "clips" / f"date={date}"
    clip_day.mkdir(parents=True)

    monkeypatch.setattr(clips, "pull_day_clips", lambda **kw: clip_day)
    monkeypatch.setattr(transcribe, "transcribe_clips", lambda paths, cache_path=None: {})
    monkeypatch.setattr(cli, "fetch_day_lines", lambda loki, d: ([], [], [], False))

    ssh_calls = []
    real_run = subprocess.run

    def fake_run(argv, *args, **kwargs):
        if argv[0] != "ssh":
            return real_run(argv, *args, **kwargs)
        ssh_calls.append(list(argv))
        local_cmd = argv[2].replace(NAS_REPORTS_ROOT, str(fake_nas))
        return real_run(["sh", "-c", local_cmd], *args, **kwargs)

    monkeypatch.setattr(nas_transport.subprocess, "run", fake_run)

    cli.run_date(
        date,
        clip_cache_root=tmp_path / "clips",
        report_root=report_root,
        transcripts_cache=None,
        loki=object(),
        nas_host="nas-user@nas-host",
        push_to_nas=True,
        push_metrics=False,
    )

    local_day = report_root / f"date={date}"
    assert (local_day / "turns.ndjson").is_file()
    assert (local_day / "report.md").is_file()

    assert len(ssh_calls) == 1
    assert ssh_calls[0][1] == "nas-user@nas-host"
    assert f"{NAS_REPORTS_ROOT}/date={date}" in ssh_calls[0][2]
    pushed_day = fake_nas / f"date={date}"
    assert sorted(p.name for p in pushed_day.iterdir()) == ["report.md", "turns.ndjson"]
    assert (pushed_day / "report.md").read_bytes() == (local_day / "report.md").read_bytes()
    assert (pushed_day / "turns.ndjson").read_bytes() == (local_day / "turns.ndjson").read_bytes()
