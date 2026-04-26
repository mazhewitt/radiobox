"""VM target description and remote-exec command construction.

The pure builders (`resolve_target`, `build_run_remote_argv`,
`build_remote_target`, `build_copy_to_guest_argv`) are unit-testable.
`run_remote` and `copy_to_guest` are thin subprocess.run shims.
"""

from __future__ import annotations

import os
import shlex
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path


class TargetError(ValueError):
    """Raised when VM target configuration is incomplete or invalid."""


@dataclass
class VMTarget:
    provider: str
    instance_name: str | None = None
    host: str | None = None
    user: str | None = None
    deploy_path: str | None = None


def resolve_target(
    *,
    provider: str | None = None,
    instance_name: str | None = None,
    host: str | None = None,
    user: str | None = None,
    deploy_path: str | None = None,
) -> VMTarget:
    """Mirror bash `resolve_vm_provider`.

    If provider is unset, defaults to 'multipass' when instance_name is set,
    otherwise 'ssh'. Validates required fields per provider.
    """
    if not provider:
        provider = "multipass" if instance_name else "ssh"

    if provider == "multipass":
        if not instance_name:
            raise TargetError("VM_INSTANCE_NAME not set for multipass provider")
        user = user or "ubuntu"
    elif provider == "ssh":
        if not host:
            raise TargetError("VM_HOST not set for ssh provider")
        if not user:
            raise TargetError("VM_USER not set for ssh provider")
    else:
        raise TargetError(
            f"VM_PROVIDER must be 'multipass' or 'ssh' (got {provider!r})"
        )

    return VMTarget(
        provider=provider,
        instance_name=instance_name,
        host=host,
        user=user,
        deploy_path=deploy_path,
    )


def build_remote_target(target: VMTarget) -> str:
    if not target.host or not target.user:
        raise TargetError("ssh target requires both host and user")
    return f"{target.user}@{target.host}"


def build_run_remote_argv(
    target: VMTarget, script: str, *, as_root: bool = False
) -> list[str]:
    """Return argv for executing `script` on the guest.

    Multipass: `multipass exec <inst> -- ...` (argv stays a list).
    SSH: arguments after the host get joined by ssh into a single command
    line, so we pre-quote with shlex.join to keep the script intact.
    """
    if target.provider == "multipass":
        if not target.instance_name:
            raise TargetError("multipass target requires instance_name")
        if as_root:
            return [
                "multipass", "exec", target.instance_name, "--",
                "sudo", "bash", "-lc", script,
            ]
        if not target.user:
            raise TargetError("multipass target requires user")
        guest_home = f"/home/{target.user}"
        return [
            "multipass", "exec", target.instance_name, "--",
            "sudo", "-H", "-u", target.user,
            "env", f"HOME={guest_home}",
            "bash", "-lc", script,
        ]

    if target.provider == "ssh":
        host_arg = build_remote_target(target)
        if as_root:
            return ["ssh", host_arg, shlex.join(["sudo", "bash", "-lc", script])]
        return ["ssh", host_arg, shlex.join(["bash", "-lc", script])]

    raise TargetError(f"unknown provider: {target.provider!r}")


def run_remote(
    target: VMTarget,
    script: str,
    *,
    as_root: bool = False,
    check: bool = True,
    capture_output: bool = False,
) -> subprocess.CompletedProcess[str]:
    argv = build_run_remote_argv(target, script, as_root=as_root)
    return subprocess.run(
        argv, check=check, capture_output=capture_output, text=True
    )


def build_copy_to_guest_argv(
    target: VMTarget,
    local_path: str | Path,
    remote_path: str,
    *,
    recursive: bool = False,
) -> list[str]:
    """Return argv for transferring a file/dir to the guest."""
    if target.provider == "multipass":
        if not target.instance_name:
            raise TargetError("multipass target requires instance_name")
        argv: list[str] = ["multipass", "transfer"]
        if recursive:
            argv.append("-r")
        argv.extend([str(local_path), f"{target.instance_name}:{remote_path}"])
        return argv

    if target.provider == "ssh":
        host_arg = build_remote_target(target)
        argv = ["scp"]
        if recursive:
            argv.append("-r")
        argv.extend([str(local_path), f"{host_arg}:{remote_path}"])
        return argv

    raise TargetError(f"unknown provider: {target.provider!r}")


def copy_to_guest(
    target: VMTarget,
    local_path: str | Path,
    remote_path: str,
    *,
    recursive: bool = False,
) -> None:
    subprocess.run(
        build_copy_to_guest_argv(target, local_path, remote_path, recursive=recursive),
        check=True,
    )


def install_file_on_guest(
    target: VMTarget,
    content: str,
    dest_path: str,
    owner: str,
    *,
    mode: str = "600",
) -> None:
    """Write `content` to `dest_path` on the guest, owned by `owner` with `mode`.

    Mirrors the bash `copy_guest_env_file` flow: stage in a per-user cache
    dir, then `install -m <mode>` into the destination as root.
    """
    if not target.user:
        raise TargetError("target requires user for staging directory")

    staging_dir = f"/home/{target.user}/.cache/radiobox-agent"
    transfer_path = (
        f"{staging_dir}/radiobox-transfer-{os.getpid()}-{Path(dest_path).name}"
    )

    run_remote(target, f"install -d -m 700 '{staging_dir}'")

    fd, local_path = tempfile.mkstemp()
    try:
        with os.fdopen(fd, "w") as f:
            f.write(content)
        copy_to_guest(target, local_path, transfer_path)
        install_cmd = (
            f"destination_dir=$(dirname '{dest_path}') && "
            f"install -d -m 755 -o '{owner}' -g '{owner}' \"$destination_dir\" && "
            f"install -m {mode} -o '{owner}' -g '{owner}' "
            f"'{transfer_path}' '{dest_path}' && "
            f"rm -f '{transfer_path}'"
        )
        run_remote(target, install_cmd, as_root=True)
    finally:
        try:
            os.unlink(local_path)
        except FileNotFoundError:
            pass
