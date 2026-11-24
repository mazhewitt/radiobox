"""pull_day_clips drives the real nas_transport.pull_dir with subprocess
stubbed at the process boundary, so the literal ssh / tar command lines,
the pipe between them, where the clips land and when the `.complete`
sentinel is written are all observable offline."""
import subprocess
from pathlib import Path

import pytest

import clips
import nas_transport


class _FakeSshProc:
    def __init__(self, argv, rc):
        self.argv = argv
        self.stdout = _FakePipe()
        self._rc = rc

    def wait(self, timeout=None):
        return self._rc


class _FakePipe:
    def close(self):
        pass


def _stub_transport(monkeypatch, *, ssh_rc=0, tar_rc=0):
    """Record the ssh Popen and the tar run; a successful tar 'extracts' a
    clip under its cwd as the real `tar xf -` would."""
    calls = {}

    def fake_popen(argv, stdout=None):
        assert stdout is subprocess.PIPE
        calls["ssh"] = _FakeSshProc(argv, ssh_rc)
        return calls["ssh"]

    def fake_run(argv, stdin=None, cwd=None, timeout=None):
        calls["tar"] = {"argv": argv, "stdin": stdin, "cwd": Path(cwd)}
        day = Path(cwd) / "date=2026-07-24"
        day.mkdir(parents=True, exist_ok=True)
        (day / "20260724T080000Z_c0.91.wav").write_bytes(b"fake-audio")
        assert not (day / clips.PULL_COMPLETE_SENTINEL).exists(), (
            "sentinel must not exist while the extraction is running"
        )
        return subprocess.CompletedProcess(argv, tar_rc)

    monkeypatch.setattr(nas_transport.subprocess, "Popen", fake_popen)
    monkeypatch.setattr(nas_transport.subprocess, "run", fake_run)
    return calls


# spec: turn-audit/clip-pull-uses-tar-over-ssh
def test_clip_pull_runs_tar_over_ssh_into_the_cache_then_writes_sentinel(
    tmp_path, monkeypatch
):
    calls = _stub_transport(monkeypatch)
    local_root = tmp_path / "clip-cache"

    dest = clips.pull_day_clips(
        date="2026-07-24", local_root=local_root, nas_host="nas@host"
    )

    assert calls["ssh"].argv == [
        "ssh",
        "nas@host",
        "cd /volume1/docker/radiobox-logs/wake-clips && tar cf - date=2026-07-24",
    ]
    assert calls["tar"]["argv"] == ["tar", "xf", "-"]
    assert calls["tar"]["stdin"] is calls["ssh"].stdout
    assert calls["tar"]["cwd"] == local_root
    assert dest == local_root / "date=2026-07-24"
    assert (dest / "20260724T080000Z_c0.91.wav").read_bytes() == b"fake-audio"
    assert (dest / clips.PULL_COMPLETE_SENTINEL).is_file()


# spec: turn-audit/clip-pull-uses-tar-over-ssh
@pytest.mark.parametrize("ssh_rc,tar_rc", [(255, 0), (0, 2)])
def test_clip_pull_failure_withholds_the_sentinel(
    tmp_path, monkeypatch, ssh_rc, tar_rc
):
    _stub_transport(monkeypatch, ssh_rc=ssh_rc, tar_rc=tar_rc)
    local_root = tmp_path / "clip-cache"

    with pytest.raises(RuntimeError):
        clips.pull_day_clips(
            date="2026-07-24", local_root=local_root, nas_host="nas@host"
        )

    assert not (
        local_root / "date=2026-07-24" / clips.PULL_COMPLETE_SENTINEL
    ).exists()
