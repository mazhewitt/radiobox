"""Tar-over-ssh transport to/from the NAS.

The NAS (`aduki-nas.local`) has a broken `scp`; every existing tool in this
repo that moves files to/from it uses `tar` piped over `ssh` instead. This
module centralises that pattern for turn_audit's two uses: pulling a day's
wake clips down, and pushing a day's audit report back up.
"""
from __future__ import annotations

import subprocess
from pathlib import Path

DEFAULT_NAS_HOST = "adukiman@aduki-nas.local"
WAKE_CLIPS_ROOT = "/volume1/docker/radiobox-logs/wake-clips"
REPORTS_ROOT = "/volume1/docker/radiobox-logs/turn-audit-reports"


def pull_dir(
    *,
    remote_root: str,
    remote_subdir: str,
    local_dest: Path,
    nas_host: str = DEFAULT_NAS_HOST,
    ssh_cmd: str = "ssh",
    timeout: float | None = None,
) -> None:
    """tar-over-ssh a remote subdir down to `local_dest` (created if absent).

    Equivalent to:
        ssh <nas_host> "cd <remote_root> && tar cf - <remote_subdir>" | tar xf -
    run with cwd=local_dest, so the subdir tree lands under local_dest.

    `timeout` (seconds) bounds the whole transfer: on expiry both ends are
    killed and RuntimeError("... timed out ...") is raised. None = unbounded.
    """
    local_dest.mkdir(parents=True, exist_ok=True)
    remote_cmd = f"cd {remote_root} && tar cf - {remote_subdir}"
    ssh_proc = subprocess.Popen(
        [ssh_cmd, nas_host, remote_cmd],
        stdout=subprocess.PIPE,
    )
    try:
        tar_proc = subprocess.run(
            ["tar", "xf", "-"],
            stdin=ssh_proc.stdout,
            cwd=local_dest,
            timeout=timeout,
        )
        if ssh_proc.stdout is not None:
            ssh_proc.stdout.close()
        ssh_rc = ssh_proc.wait(timeout=timeout)
    except subprocess.TimeoutExpired as exc:
        ssh_proc.kill()
        ssh_proc.wait()
        raise RuntimeError(
            f"nas_transport.pull_dir: {remote_subdir} timed out after {timeout}s"
        ) from exc
    if ssh_rc != 0:
        raise RuntimeError(f"nas_transport.pull_dir: ssh exited {ssh_rc}")
    if tar_proc.returncode != 0:
        raise RuntimeError(
            f"nas_transport.pull_dir: tar extraction exited {tar_proc.returncode}"
        )


def push_files(
    *,
    local_dir: Path,
    filenames: list[str],
    remote_root: str,
    remote_subdir: str,
    nas_host: str = DEFAULT_NAS_HOST,
    ssh_cmd: str = "ssh",
) -> None:
    """tar-over-ssh push files from `local_dir` up into
    `<remote_root>/<remote_subdir>/`, creating the remote dir if needed.

    Equivalent to:
        tar cf - -C <local_dir> <filenames...> \
          | ssh <nas_host> "mkdir -p <remote_root>/<remote_subdir> && \
              tar xf - -C <remote_root>/<remote_subdir>"
    """
    if not filenames:
        return
    remote_dest = f"{remote_root}/{remote_subdir}"
    remote_cmd = f"mkdir -p {remote_dest} && tar xf - -C {remote_dest}"
    tar_proc = subprocess.Popen(
        ["tar", "cf", "-", "-C", str(local_dir), *filenames],
        stdout=subprocess.PIPE,
    )
    ssh_proc = subprocess.run(
        [ssh_cmd, nas_host, remote_cmd],
        stdin=tar_proc.stdout,
    )
    if tar_proc.stdout is not None:
        tar_proc.stdout.close()
    tar_rc = tar_proc.wait()
    if tar_rc != 0:
        raise RuntimeError(f"nas_transport.push_files: tar exited {tar_rc}")
    if ssh_proc.returncode != 0:
        raise RuntimeError(
            f"nas_transport.push_files: ssh exited {ssh_proc.returncode}"
        )
