#!/usr/bin/env python3
"""Create or refresh the laptop-hosted Lima VM and ensure SSH reachability.

Stops at VM creation and SSH setup. Runtime provisioning (packages,
env files, images, Quadlets) is handled by the Ansible bootstrap
playbook: ansible-playbook deploy/ansible/bootstrap.yml --limit laptop_vms
"""

from __future__ import annotations

import getpass
import os
import shlex
import shutil
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from deploy._lib import lima  # noqa: E402

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent.parent


@dataclass
class Config:
    instance_name: str
    vm_template: str
    vm_type: str
    audio_device: str | None
    vm_cpus: str
    vm_memory_gib: str
    vm_disk_gib: str
    vm_user: str
    local_ssh_public_key_path: str
    dry_run: bool


def _env_bool(env: Mapping[str, str], name: str, default: bool) -> bool:
    raw = env.get(name)
    if raw is None or raw == "":
        return default
    return raw == "1" or raw.lower() in ("true", "yes")


def make_config(
    env: Mapping[str, str] | None = None,
    *,
    current_user: str | None = None,
) -> Config:
    env = env if env is not None else os.environ
    local_user = env.get("LOCAL_USER") or current_user or getpass.getuser()
    vm_user = env.get("VM_USER") or local_user
    vm_type = env.get("VM_TYPE", "vz")
    if "LIMA_AUDIO_DEVICE" in env:
        audio_device = env.get("LIMA_AUDIO_DEVICE") or None
    else:
        audio_device = "vz" if vm_type == "vz" else None
    return Config(
        instance_name=env.get("INSTANCE_NAME", "radiobox-lima-validate-vz"),
        vm_template=env.get("VM_TEMPLATE", "template:debian"),
        vm_type=vm_type,
        audio_device=audio_device,
        vm_cpus=env.get("VM_CPUS", "4"),
        vm_memory_gib=env.get("VM_MEMORY_GIB", "4"),
        vm_disk_gib=env.get("VM_DISK_GIB", "100"),
        vm_user=vm_user,
        local_ssh_public_key_path=env.get("LOCAL_SSH_PUBLIC_KEY_PATH", ""),
        dry_run=_env_bool(env, "DRY_RUN", False),
    )


def log(msg: str) -> None:
    print(f"→ {msg}")


def die(msg: str) -> None:
    print(f"Error: {msg}", file=sys.stderr)
    sys.exit(1)


def require_command(cmd: str) -> None:
    if shutil.which(cmd) is None:
        die(f"required command not found: {cmd}")


def validate_vm_driver(cfg: Config) -> None:
    if cfg.vm_type not in {"vz", "qemu"}:
        die(f"VM_TYPE must be either 'vz' or 'qemu' (got {cfg.vm_type!r})")

    if cfg.vm_type == "qemu":
        require_command("qemu-system-aarch64")


def build_lima_start_argv(cfg: Config) -> list[str]:
    argv = [
        "limactl",
        "start",
        "-y",
        "--name",
        cfg.instance_name,
        "--vm-type",
        cfg.vm_type,
        "--cpus",
        cfg.vm_cpus,
        "--memory",
        cfg.vm_memory_gib,
        "--disk",
        cfg.vm_disk_gib,
        "--port-forward",
        "3000:3000,static=true",
        "--port-forward",
        "8080:8080,static=true",
        "--port-forward",
        "9222:9222,static=true",
    ]
    if cfg.vm_type == "qemu":
        argv.append("--mount-none")
    if cfg.audio_device:
        argv.extend(["--set", f'.audio.device="{cfg.audio_device}"'])
    argv.append(cfg.vm_template)
    return argv


class Runner:
    def __init__(self, dry_run: bool) -> None:
        self.dry_run = dry_run

    def run(
        self,
        argv: list[str],
        *,
        check: bool = True,
        capture_output: bool = False,
    ) -> subprocess.CompletedProcess[str]:
        if self.dry_run:
            print("+ " + " ".join(shlex.quote(a) for a in argv))
            return subprocess.CompletedProcess(argv, 0, "", "")
        return subprocess.run(
            argv, check=check, capture_output=capture_output, text=True
        )


def find_local_ssh_public_key(
    explicit: str = "",
    *,
    home: Path | None = None,
    candidates: tuple[str, ...] = ("id_ed25519.pub", "id_rsa.pub"),
) -> Path:
    if explicit:
        path = Path(explicit)
        if not path.is_file():
            raise FileNotFoundError(
                f"LOCAL_SSH_PUBLIC_KEY_PATH does not exist: {explicit}"
            )
        return path

    home_dir = home or Path.home()
    for name in candidates:
        candidate = home_dir / ".ssh" / name
        if candidate.is_file():
            return candidate

    raise FileNotFoundError(
        "no local SSH public key found. Create ~/.ssh/id_ed25519.pub or "
        "set LOCAL_SSH_PUBLIC_KEY_PATH before rerunning bootstrap."
    )


def find_matching_private_ssh_key(public_key_path: Path) -> Path | None:
    if public_key_path.suffix != ".pub":
        return None

    private_key_path = public_key_path.with_suffix("")
    if private_key_path.is_file():
        return private_key_path

    return None


def ensure_instance(runner: Runner, cfg: Config) -> None:
    state = "Running" if runner.dry_run else lima.instance_state(cfg.instance_name)
    if runner.dry_run or state:
        if state != "Running":
            log(f"Starting existing Lima instance: {cfg.instance_name}")
            runner.run(["limactl", "start", cfg.instance_name])
        else:
            log(f"Reusing existing Lima instance: {cfg.instance_name}")
        return

    log(f"Launching new Lima instance: {cfg.instance_name}")
    runner.run(build_lima_start_argv(cfg))


def build_guest_login_user_script(user: str, remote_key: str) -> str:
    return f"""set -euo pipefail
if ! id -u '{user}' >/dev/null 2>&1; then
    sudo useradd -m -s /bin/bash -G sudo '{user}'
fi
sudo usermod -aG sudo '{user}'
home_dir="$(getent passwd '{user}' | cut -d: -f6)"
if [ -z "$home_dir" ]; then
    echo 'Could not resolve home directory for {user}' >&2
    exit 1
fi
sudo install -d -m 700 -o '{user}' -g '{user}' "$home_dir/.ssh"
sudo touch "$home_dir/.ssh/authorized_keys"
pubkey="$(cat '{remote_key}')"
if ! sudo grep -Fqx "$pubkey" "$home_dir/.ssh/authorized_keys"; then
    printf '%s\\n' "$pubkey" | sudo tee -a "$home_dir/.ssh/authorized_keys" >/dev/null
fi
sudo chown '{user}:{user}' "$home_dir/.ssh/authorized_keys"
sudo chmod 600 "$home_dir/.ssh/authorized_keys"
printf '%s\\n' '{user} ALL=(ALL) NOPASSWD:ALL' | sudo tee '/etc/sudoers.d/90-radiobox-{user}' >/dev/null
sudo chmod 440 '/etc/sudoers.d/90-radiobox-{user}'
sudo systemctl enable ssh >/dev/null 2>&1 || true
sudo systemctl start ssh >/dev/null 2>&1 || true
rm -f '{remote_key}'
"""


def ensure_guest_login_user(runner: Runner, cfg: Config, ssh_key_path: Path) -> None:
    staging_dir = "/tmp/radiobox-agent"
    remote_key = f"{staging_dir}/radiobox-local-user-key.pub"
    log(f"Ensuring guest login user '{cfg.vm_user}' exists and has your SSH key")
    runner.run(
        [
            "limactl",
            "shell",
            cfg.instance_name,
            "--",
            "sudo",
            "install",
            "-d",
            "-m",
            "1777",
            staging_dir,
        ]
    )
    runner.run(
        [
            "limactl",
            "copy",
            str(ssh_key_path),
            f"{cfg.instance_name}:{remote_key}",
        ]
    )

    script = build_guest_login_user_script(cfg.vm_user, remote_key)
    runner.run(["limactl", "shell", cfg.instance_name, "--", "bash", "-lc", script])


def assert_ssh_reachable(
    runner: Runner,
    cfg: Config,
    ssh_public_key_path: Path | None = None,
) -> tuple[str, str]:
    """Verify SSH is working and return (host, port)."""
    ssh_addr = (
        "127.0.0.1:0"
        if runner.dry_run
        else (lima.instance_ssh_address(cfg.instance_name) or "127.0.0.1:0")
    )
    host = ssh_addr.split(":")[0]
    port = ssh_addr.split(":")[1] if ":" in ssh_addr else "22"

    if runner.dry_run:
        log(f"Dry-run: skipping SSH reachability check for {cfg.vm_user}@{host}:{port}")
        return host, port

    # Test SSH connection
    ssh_argv = [
        "ssh",
        "-o",
        "StrictHostKeyChecking=accept-new",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "BatchMode=yes",
    ]
    if ssh_public_key_path is not None:
        ssh_private_key_path = find_matching_private_ssh_key(ssh_public_key_path)
        if ssh_private_key_path is not None:
            ssh_argv.extend(
                [
                    "-o",
                    "IdentitiesOnly=yes",
                    "-i",
                    str(ssh_private_key_path),
                ]
            )
    ssh_argv.extend(
        [
            "-p",
            port,
            f"{cfg.vm_user}@{host}",
            "echo 'SSH reachable'",
        ]
    )

    result = runner.run(
        ssh_argv,
        check=False,
        capture_output=True,
    )
    if result.returncode != 0:
        details = (result.stderr or result.stdout).strip()
        detail_suffix = f" SSH said: {details}" if details else ""
        die(
            f"SSH reachability check failed for {cfg.vm_user}@{host}:{port}. "
            f"Check lima instance state and SSH keys.{detail_suffix}"
        )

    log(f"SSH reachable: {cfg.vm_user}@{host}:{port}")
    return host, port


def assert_qemu_audio_contract(runner: Runner, cfg: Config) -> None:
    """If qemu, verify ALSA audio is available in the guest."""
    if cfg.vm_type != "qemu":
        return

    if runner.dry_run:
        log("Dry-run: skipping qemu audio contract assertion")
        return

    check_script = (
        "set -euo pipefail; "
        "uname -r; "
        "sudo modinfo snd_hda_intel >/dev/null 2>&1; "
        "test -c /dev/snd/controlC0; "
        "sudo aplay -l >/dev/null 2>&1"
    )
    result = runner.run(
        ["limactl", "shell", cfg.instance_name, "--", "bash", "-lc", check_script],
        check=False,
    )
    if result.returncode != 0:
        die(
            "qemu guest did not expose the expected ALSA contract after bootstrap "
            "(snd_hda_intel + /dev/snd/controlC0 + aplay -l)."
        )


def main() -> int:
    cfg = make_config()
    runner = Runner(cfg.dry_run)

    validate_vm_driver(cfg)
    require_command("limactl")

    ensure_instance(runner, cfg)

    ssh_key_path = find_local_ssh_public_key(cfg.local_ssh_public_key_path)
    log(f"Using local SSH public key: {ssh_key_path}")

    ensure_guest_login_user(runner, cfg, ssh_key_path)

    host, port = assert_ssh_reachable(runner, cfg, ssh_key_path)

    assert_qemu_audio_contract(runner, cfg)

    print(
        f"""
Bootstrap complete.

Instance:        {cfg.instance_name}
VM type:         {cfg.vm_type}
Audio device:    {cfg.audio_device or '<unset>'}
SSH endpoint:    {host}:{port}
Guest user:      {cfg.vm_user}

Next steps:
  export RADIOBOX_LIMA_SSH_HOST={host}
  export RADIOBOX_LIMA_SSH_PORT={port}
  export RADIOBOX_LIMA_SSH_USER={cfg.vm_user}
  ansible-playbook deploy/ansible/bootstrap.yml --limit laptop_vms
"""
    )

    return 0


if __name__ == "__main__":
    sys.exit(main())