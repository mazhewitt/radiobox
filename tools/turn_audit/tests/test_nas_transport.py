"""nas_transport tests: verify command construction without touching the
network. Real ssh/tar are stubbed with a tiny local script so the test
stays offline and fast."""
import stat
from pathlib import Path

import nas_transport


def _make_fake_ssh(tmp_path: Path, remote_root: Path) -> Path:
    """A fake `ssh` that ignores the host arg and runs the remote shell
    command locally (against `remote_root` instead of a real NAS), so
    pull_dir's `tar cf - <subdir>` piped through it actually produces
    bytes."""
    script = tmp_path / "fake_ssh.sh"
    script.write_text(
        "#!/bin/sh\n"
        "# args: $1=host $2=remote_cmd\n"
        f'cd "{remote_root}" && sh -c "$2"\n'
    )
    script.chmod(script.stat().st_mode | stat.S_IEXEC)
    return script


def test_pull_dir_extracts_remote_subdir(tmp_path):
    remote_root = tmp_path / "remote"
    (remote_root / "date=2026-07-24").mkdir(parents=True)
    (remote_root / "date=2026-07-24" / "clip.wav").write_bytes(b"fake-audio")

    fake_ssh = _make_fake_ssh(tmp_path, remote_root)
    local_dest = tmp_path / "local"

    nas_transport.pull_dir(
        remote_root=str(remote_root),
        remote_subdir="date=2026-07-24",
        local_dest=local_dest,
        nas_host="ignored@host",
        ssh_cmd=str(fake_ssh),
    )

    pulled = local_dest / "date=2026-07-24" / "clip.wav"
    assert pulled.read_bytes() == b"fake-audio"


def test_push_files_lands_in_remote_subdir(tmp_path):
    remote_root = tmp_path / "remote_reports"
    remote_root.mkdir()
    fake_ssh = _make_fake_ssh(tmp_path, remote_root)

    local_dir = tmp_path / "local_reports" / "date=2026-07-24"
    local_dir.mkdir(parents=True)
    (local_dir / "turns.ndjson").write_text('{"a": 1}\n')

    nas_transport.push_files(
        local_dir=local_dir,
        filenames=["turns.ndjson"],
        remote_root=str(remote_root),
        remote_subdir="date=2026-07-24",
        nas_host="ignored@host",
        ssh_cmd=str(fake_ssh),
    )

    pushed = remote_root / "date=2026-07-24" / "turns.ndjson"
    assert pushed.read_text() == '{"a": 1}\n'


def test_push_files_no_filenames_is_a_no_op(tmp_path):
    # Must not shell out at all -- an ssh_cmd that always fails proves it.
    nas_transport.push_files(
        local_dir=tmp_path,
        filenames=[],
        remote_root="/irrelevant",
        remote_subdir="date=2026-07-24",
        nas_host="ignored@host",
        ssh_cmd="/bin/false",
    )


def test_pull_dir_times_out_on_a_stalled_ssh(tmp_path):
    import time
    import pytest

    stalled = tmp_path / "stalled_ssh.sh"
    stalled.write_text("#!/bin/sh\nexec sleep 60\n")
    stalled.chmod(stalled.stat().st_mode | stat.S_IEXEC)
    start = time.monotonic()
    with pytest.raises(RuntimeError, match="timed out"):
        nas_transport.pull_dir(
            remote_root="/irrelevant",
            remote_subdir="date=2026-07-24",
            local_dest=tmp_path / "local",
            nas_host="ignored@host",
            ssh_cmd=str(stalled),
            timeout=1,
        )
    assert time.monotonic() - start < 30
