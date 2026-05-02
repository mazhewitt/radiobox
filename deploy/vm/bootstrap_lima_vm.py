#!/usr/bin/env python3
"""Create or refresh the laptop-hosted Lima VM and deploy resolver.

It provisions a Debian guest, enables a guest login user + SSH key, runs deploy/vm/setup.sh,
then deploys resolver via deploy_vm.py.
"""

from __future__ import annotations

import getpass
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from deploy._lib import env_file, lima  # noqa: E402

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent.parent
RESOLVER_DIR = REPO_ROOT / "resolver"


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
    vm_deploy_path: str
    local_ssh_public_key_path: str
    write_local_env: bool
    run_smoke_test: bool
    deploy_resolver: bool
    expect_vpn_connected: str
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
        vm_deploy_path=env.get("VM_DEPLOY_PATH") or f"/home/{vm_user}/resolver",
        local_ssh_public_key_path=env.get("LOCAL_SSH_PUBLIC_KEY_PATH", ""),
        write_local_env=_env_bool(env, "WRITE_LOCAL_ENV", True),
        run_smoke_test=_env_bool(env, "RUN_SMOKE_TEST", True),
        deploy_resolver=_env_bool(env, "DEPLOY_RESOLVER", True),
        expect_vpn_connected=env.get("EXPECT_VPN_CONNECTED", ""),
        dry_run=_env_bool(env, "DRY_RUN", False),
    )


def log(msg: str) -> None:
    print(f"→ {msg}")


def warn(msg: str) -> None:
    print(f"Warning: {msg}", file=sys.stderr)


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


SEED_ENV_KEYS_FROM_LOCAL = (
    "BBC_ID_EMAIL",
    "BBC_ID_PASSWORD",
    "STORAGE_STATE_PATH",
    "PORT",
    "HOST",
    "CDP_PORT",
)
SEED_ENV_DEFAULTS = {
    "STORAGE_STATE_PATH": "bbc-storage-state.json",
    "PORT": "3000",
    "HOST": "0.0.0.0",
    "CDP_PORT": "9222",
}


def build_seed_env_contents(local_env_path: Path, chromium_binary: str) -> str:
    out: list[tuple[str, str]] = []
    seen: set[str] = set()

    if local_env_path.exists():
        for key in SEED_ENV_KEYS_FROM_LOCAL:
            value = env_file.read_value(local_env_path, key)
            if value:
                out.append((key, value))
                seen.add(key)

    for key, default in SEED_ENV_DEFAULTS.items():
        if key not in seen:
            out.append((key, default))
            seen.add(key)

    out.append(("CHROMIUM_BINARY", chromium_binary))
    return "".join(f"{k}={v}\n" for k, v in out)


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


def run_lima(runner: Runner, cfg: Config, script: str, *, as_root: bool = False) -> None:
    if as_root:
        runner.run(
            [
                "limactl",
                "shell",
                cfg.instance_name,
                "--",
                "sudo",
                "bash",
                "-lc",
                script,
            ]
        )
        return

    guest_home = f"/home/{cfg.vm_user}"
    runner.run(
        [
            "limactl",
            "shell",
            cfg.instance_name,
            "--",
            "sudo",
            "-H",
            "-u",
            cfg.vm_user,
            "env",
            f"HOME={guest_home}",
            "bash",
            "-lc",
            script,
        ]
    )


def build_guest_setup_script(cfg: Config, remote_setup: str) -> str:
    return (
        f"sudo -H -u '{cfg.vm_user}' env HOME='/home/{cfg.vm_user}' "
        f"VM_TYPE='{cfg.vm_type}' bash '{remote_setup}' '{cfg.vm_deploy_path}'"
    )


def guest_requests_reboot(runner: Runner, cfg: Config) -> bool:
    if runner.dry_run:
        return cfg.vm_type == "qemu"

    result = runner.run(
        [
            "limactl",
            "shell",
            cfg.instance_name,
            "--",
            "bash",
            "-lc",
            "test -f /tmp/radiobox-reboot-required",
        ],
        check=False,
    )
    return result.returncode == 0


def restart_instance(runner: Runner, cfg: Config) -> None:
    log(f"Restarting Lima instance to activate guest kernel changes: {cfg.instance_name}")
    runner.run(["limactl", "stop", cfg.instance_name])
    runner.run(["limactl", "start", cfg.instance_name])


def assert_qemu_audio_contract(runner: Runner, cfg: Config) -> None:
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


def run_guest_setup(runner: Runner, cfg: Config) -> bool:
    remote_setup = "/tmp/radiobox-guest-setup.sh"
    log("Copying guest provisioning script")
    runner.run(
        [
            "limactl",
            "copy",
            str(SCRIPT_DIR / "setup.sh"),
            f"{cfg.instance_name}:{remote_setup}",
        ]
    )

    log("Running guest provisioning script")
    inner = build_guest_setup_script(cfg, remote_setup)
    result = runner.run(
        ["limactl", "shell", cfg.instance_name, "--", "bash", "-lc", inner],
        check=False,
    )
    if result.returncode != 0:
        die(
            "guest provisioning failed. Check deploy/vm/setup.sh output and "
            "retry bootstrap."
        )
    return guest_requests_reboot(runner, cfg)


def ensure_guest_login_user(runner: Runner, cfg: Config, ssh_key_path: Path) -> None:
    remote_key = "/tmp/radiobox-local-user-key.pub"
    log(f"Ensuring guest login user '{cfg.vm_user}' exists and has your SSH key")
    runner.run(
        [
            "limactl",
            "copy",
            str(ssh_key_path),
            f"{cfg.instance_name}:{remote_key}",
        ]
    )

    user = cfg.vm_user
    script = f"""set -euo pipefail
if ! id -u '{user}' >/dev/null 2>&1; then
  sudo useradd -m -s /bin/bash -G sudo '{user}'
fi
sudo usermod -aG sudo '{user}'
sudo install -d -m 700 -o '{user}' -g '{user}' '/home/{user}/.ssh'
sudo touch '/home/{user}/.ssh/authorized_keys'
pubkey="$(cat '{remote_key}')"
if ! sudo grep -Fqx "$pubkey" '/home/{user}/.ssh/authorized_keys'; then
  printf '%s\\n' "$pubkey" | sudo tee -a '/home/{user}/.ssh/authorized_keys' >/dev/null
fi
sudo chown '{user}:{user}' '/home/{user}/.ssh/authorized_keys'
sudo chmod 600 '/home/{user}/.ssh/authorized_keys'
printf '%s\\n' '{user} ALL=(ALL) NOPASSWD:ALL' | sudo tee '/etc/sudoers.d/90-radiobox-{user}' >/dev/null
sudo chmod 440 '/etc/sudoers.d/90-radiobox-{user}'
sudo systemctl enable ssh >/dev/null 2>&1 || true
sudo systemctl start ssh >/dev/null 2>&1 || true
rm -f '{remote_key}'
"""
    runner.run(["limactl", "shell", cfg.instance_name, "--", "bash", "-lc", script])


CHROMIUM_DETECT_CANDIDATES = (
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
    "/snap/chromium/current/usr/lib/chromium-browser/chrome",
    "/snap/bin/chromium",
)


def detect_guest_chromium_binary(runner: Runner, cfg: Config) -> str:
    if runner.dry_run:
        return "/usr/bin/chromium"

    script = (
        "for candidate in "
        + " ".join(CHROMIUM_DETECT_CANDIDATES)
        + '; do [[ -x "$candidate" ]] && { echo "$candidate"; exit 0; }; done; exit 1'
    )
    result = subprocess.run(
        ["limactl", "shell", cfg.instance_name, "--", "bash", "-lc", script],
        capture_output=True,
        text=True,
    )
    binary = result.stdout.strip()
    if result.returncode != 0 or not binary:
        die(f"could not detect Chromium binary inside {cfg.instance_name}")
    return binary


def update_local_env(
    runner: Runner,
    cfg: Config,
    chromium_binary: str,
) -> None:
    if not cfg.write_local_env:
        return

    env_path = RESOLVER_DIR / ".env"
    if not env_path.exists():
        log("Creating local resolver/.env from .env.example")
        if runner.dry_run:
            print(f"+ cp {RESOLVER_DIR / '.env.example'} {env_path}")
        else:
            shutil.copy(RESOLVER_DIR / ".env.example", env_path)

    if runner.dry_run:
        print(
            f"+ update {env_path} with VM_PROVIDER=lima VM_INSTANCE_NAME={cfg.instance_name} "
            f"VM_HOST=127.0.0.1 VM_USER={cfg.vm_user} VM_DEPLOY_PATH={cfg.vm_deploy_path} "
            f"RESOLVER_URL=http://127.0.0.1:3000 CHROMIUM_BINARY={chromium_binary}"
        )
        return

    env_file.upsert_value(env_path, "VM_PROVIDER", "lima")
    env_file.upsert_value(env_path, "VM_INSTANCE_NAME", cfg.instance_name)
    env_file.upsert_value(env_path, "VM_HOST", "127.0.0.1")
    env_file.upsert_value(env_path, "VM_USER", cfg.vm_user)
    env_file.upsert_value(env_path, "VM_DEPLOY_PATH", cfg.vm_deploy_path)
    env_file.upsert_value(env_path, "RESOLVER_URL", "http://127.0.0.1:3000")
    env_file.upsert_value(env_path, "CHROMIUM_BINARY", chromium_binary)


def deploy_resolver(runner: Runner) -> None:
    log("Deploying resolver via deploy_vm.py")
    runner.run([str(SCRIPT_DIR / "deploy_vm.py")])


def run_smoke_test(runner: Runner, cfg: Config) -> bool:
    if not cfg.run_smoke_test:
        return True

    url = "http://127.0.0.1:3000"
    log(f"Running VM smoke test against {url}")

    if runner.dry_run:
        prefix = f"RESOLVER_URL={url} "
        if cfg.expect_vpn_connected:
            prefix += f"EXPECT_VPN_CONNECTED={cfg.expect_vpn_connected} "
        print(f"+ {prefix}{shlex.quote(str(SCRIPT_DIR / 'smoke_test.py'))}")
        return True

    smoke_env = {**os.environ, "RESOLVER_URL": url}
    if cfg.expect_vpn_connected:
        smoke_env["EXPECT_VPN_CONNECTED"] = cfg.expect_vpn_connected

    for attempt in range(1, 6):
        result = subprocess.run([str(SCRIPT_DIR / "smoke_test.py")], env=smoke_env)
        if result.returncode == 0:
            return True
        if attempt < 5:
            warn(f"smoke test failed on attempt {attempt}; retrying in 3s")
            time.sleep(3)

    warn("smoke test did not pass; showing resolver status")
    subprocess.run(
        [
            "limactl",
            "shell",
            cfg.instance_name,
            "--",
            "bash",
            "-lc",
            "sudo systemctl status resolver --no-pager || true",
        ]
    )
    return False


def main() -> int:
    cfg = make_config()
    runner = Runner(cfg.dry_run)

    validate_vm_driver(cfg)
    require_command("limactl")
    require_command("npm")

    ensure_instance(runner, cfg)

    ssh_addr = "127.0.0.1:0" if runner.dry_run else (lima.instance_ssh_address(cfg.instance_name) or "127.0.0.1:0")
    log(f"Lima SSH endpoint: {ssh_addr}")

    ssh_key_path = find_local_ssh_public_key(cfg.local_ssh_public_key_path)
    log(f"Using local SSH public key: {ssh_key_path}")

    ensure_guest_login_user(runner, cfg, ssh_key_path)
    reboot_required = run_guest_setup(runner, cfg)
    if reboot_required:
        restart_instance(runner, cfg)
    assert_qemu_audio_contract(runner, cfg)

    chromium_binary = detect_guest_chromium_binary(runner, cfg)
    log(f"Guest Chromium binary: {chromium_binary}")

    update_local_env(runner, cfg, chromium_binary)
    if cfg.deploy_resolver:
        deploy_resolver(runner)
        smoke_ok = run_smoke_test(runner, cfg)
    else:
        log("Skipping legacy resolver deploy because DEPLOY_RESOLVER=0")
        smoke_ok = True

    print(
        f"""
Bootstrap complete.

Instance:        {cfg.instance_name}
VM type:         {cfg.vm_type}
Audio device:    {cfg.audio_device or '<unset>'}
SSH endpoint:    {ssh_addr}
Guest user:      {cfg.vm_user}
Deploy path:     {cfg.vm_deploy_path}
Chromium binary: {chromium_binary}

If NordVPN or BBC credentials were missing during provisioning, fix them in
resolver/.env and rerun this script.
"""
    )

    return 0 if smoke_ok else 1


if __name__ == "__main__":
    sys.exit(main())
