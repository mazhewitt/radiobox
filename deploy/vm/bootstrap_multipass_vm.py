#!/usr/bin/env python3
"""Create or refresh the laptop-hosted Multipass VM and deploy vm-service.

Replaces bootstrap-multipass-vm.sh. Honours the same environment overrides:
  INSTANCE_NAME, VM_IMAGE, VM_CPUS, VM_MEMORY, VM_DISK, BOOTSTRAP_USER,
  LOCAL_USER, VM_USER, VM_DEPLOY_PATH, LOCAL_SSH_PUBLIC_KEY_PATH,
  WRITE_LOCAL_ENV, RUN_SMOKE_TEST, EXPECT_VPN_CONNECTED, DRY_RUN.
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

# Make `deploy._lib` importable regardless of cwd
sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from deploy._lib import env_file, multipass  # noqa: E402

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent.parent
VM_SERVICE_DIR = REPO_ROOT / "vm-service"


# --- Configuration --------------------------------------------------------


@dataclass
class Config:
    instance_name: str
    vm_image: str
    vm_cpus: str
    vm_memory: str
    vm_disk: str
    bootstrap_user: str
    local_user: str
    vm_user: str
    vm_deploy_path: str
    local_ssh_public_key_path: str
    write_local_env: bool
    run_smoke_test: bool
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
    return Config(
        instance_name=env.get("INSTANCE_NAME", "radiobox-vm"),
        vm_image=env.get("VM_IMAGE", "24.04"),
        vm_cpus=env.get("VM_CPUS", "2"),
        vm_memory=env.get("VM_MEMORY", "4G"),
        vm_disk=env.get("VM_DISK", "20G"),
        bootstrap_user=env.get("BOOTSTRAP_USER", "ubuntu"),
        local_user=local_user,
        vm_user=vm_user,
        vm_deploy_path=env.get("VM_DEPLOY_PATH") or f"/home/{vm_user}/vm-service",
        local_ssh_public_key_path=env.get("LOCAL_SSH_PUBLIC_KEY_PATH", ""),
        write_local_env=_env_bool(env, "WRITE_LOCAL_ENV", True),
        run_smoke_test=_env_bool(env, "RUN_SMOKE_TEST", True),
        expect_vpn_connected=env.get("EXPECT_VPN_CONNECTED", ""),
        dry_run=_env_bool(env, "DRY_RUN", False),
    )


# --- Logging --------------------------------------------------------------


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


# --- Runner ---------------------------------------------------------------


class Runner:
    """Thin subprocess shim with DRY_RUN support."""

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


# --- Pure helpers (unit-tested) -------------------------------------------


def find_local_ssh_public_key(
    explicit: str = "",
    *,
    home: Path | None = None,
    candidates: tuple[str, ...] = ("id_ed25519.pub", "id_rsa.pub"),
) -> Path:
    """Return the local SSH public key path.

    Mirrors bash `local_ssh_public_key_path`: an explicit path wins, otherwise
    look for ~/.ssh/id_ed25519.pub then id_rsa.pub.
    """
    if explicit:
        p = Path(explicit)
        if not p.is_file():
            raise FileNotFoundError(
                f"LOCAL_SSH_PUBLIC_KEY_PATH does not exist: {explicit}"
            )
        return p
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
    "BBC_ID_EMAIL", "BBC_ID_PASSWORD", "STORAGE_STATE_PATH", "PORT", "HOST", "CDP_PORT",
)
SEED_ENV_DEFAULTS = {
    "STORAGE_STATE_PATH": "bbc-storage-state.json",
    "PORT": "3000",
    "HOST": "0.0.0.0",
    "CDP_PORT": "9222",
}


def build_seed_env_contents(local_env_path: Path, chromium_binary: str) -> str:
    """Build the `.env` contents seeded onto the guest by `seed_guest_env`."""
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


# --- Multipass orchestration ---------------------------------------------


def ensure_instance(runner: Runner, cfg: Config) -> None:
    if runner.dry_run or multipass.instance_exists(cfg.instance_name):
        state = "Running" if runner.dry_run else multipass.instance_state(cfg.instance_name)
        if state != "Running":
            log(f"Starting existing Multipass instance: {cfg.instance_name}")
            runner.run(["multipass", "start", cfg.instance_name])
        else:
            log(f"Reusing existing Multipass instance: {cfg.instance_name}")
        return

    log(f"Launching new Multipass instance: {cfg.instance_name}")
    runner.run([
        "multipass", "launch", cfg.vm_image,
        "--name", cfg.instance_name,
        "--cpus", cfg.vm_cpus,
        "--disk", cfg.vm_disk,
        "--memory", cfg.vm_memory,
        "--timeout", "600",
    ])


def get_instance_ip(runner: Runner, cfg: Config) -> str:
    if runner.dry_run:
        return "127.0.0.1"
    ip = multipass.instance_ip(cfg.instance_name)
    if not ip or ip == "--":
        die(f"could not determine guest IP for {cfg.instance_name}")
    return ip


def run_guest_setup(runner: Runner, cfg: Config) -> None:
    remote_setup = "/tmp/radiobox-guest-setup.sh"
    guest_home = f"/home/{cfg.vm_user}"

    log("Copying guest provisioning script")
    runner.run([
        "multipass", "transfer",
        str(SCRIPT_DIR / "setup.sh"),
        f"{cfg.instance_name}:{remote_setup}",
    ])

    log("Running guest provisioning script")
    inner = (
        f"sudo -H -u '{cfg.vm_user}' env HOME='{guest_home}' "
        f"bash '{remote_setup}' '{cfg.vm_deploy_path}'"
    )
    result = runner.run(
        ["multipass", "exec", cfg.instance_name, "--", "bash", "-lc", inner],
        check=False,
    )
    if result.returncode != 0:
        die(
            "guest provisioning failed. On Ubuntu 24.04 the usual blocker is "
            f"NordVPN CLI install/auth. Install and authenticate NordVPN in "
            f"'{cfg.instance_name}', then rerun this script."
        )


def ensure_guest_login_user(runner: Runner, cfg: Config, ssh_key_path: Path) -> None:
    remote_key = "/tmp/radiobox-local-user-key.pub"
    log(f"Ensuring guest login user '{cfg.vm_user}' exists and has your SSH key")
    runner.run([
        "multipass", "transfer",
        str(ssh_key_path),
        f"{cfg.instance_name}:{remote_key}",
    ])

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
    runner.run([
        "multipass", "exec", cfg.instance_name, "--",
        "bash", "-lc", script,
    ])


def trust_guest_host_key(runner: Runner, ip: str) -> None:
    require_command("ssh-keyscan")
    require_command("ssh-keygen")
    log(f"Refreshing local known_hosts entry for {ip}")
    known_hosts = Path.home() / ".ssh" / "known_hosts"

    if runner.dry_run:
        print(f"+ ssh-keygen -R {shlex.quote(ip)} >/dev/null 2>&1 || true")
        print(f"+ ssh-keyscan -H {shlex.quote(ip)} >> {shlex.quote(str(known_hosts))}")
        return

    subprocess.run(["ssh-keygen", "-R", ip], capture_output=True)
    known_hosts.parent.mkdir(parents=True, exist_ok=True)
    keyscan = subprocess.run(
        ["ssh-keyscan", "-H", ip], capture_output=True, text=True, check=True
    )
    with known_hosts.open("a") as f:
        f.write(keyscan.stdout)


def verify_passwordless_ssh(runner: Runner, cfg: Config, ip: str) -> None:
    log(f"Verifying passwordless SSH to {cfg.vm_user}@{ip}")
    if runner.dry_run:
        print(
            f"+ ssh -o BatchMode=yes -o StrictHostKeyChecking=yes "
            f"{cfg.vm_user}@{ip} true"
        )
        return
    result = subprocess.run(
        [
            "ssh",
            "-o", "BatchMode=yes",
            "-o", "StrictHostKeyChecking=yes",
            f"{cfg.vm_user}@{ip}", "true",
        ],
        capture_output=True,
    )
    if result.returncode != 0:
        die(
            f"passwordless SSH verification failed for {cfg.vm_user}@{ip}. "
            "Ensure your local SSH key is usable without an interactive "
            "passphrase and rerun bootstrap."
        )


CHROMIUM_DETECT_CANDIDATES = (
    "/usr/bin/chromium",
    "/snap/chromium/current/usr/lib/chromium-browser/chrome",
    "/snap/bin/chromium",
    "/usr/bin/chromium-browser",
)


def detect_guest_chromium_binary(runner: Runner, cfg: Config) -> str:
    if runner.dry_run:
        return "/snap/chromium/current/usr/lib/chromium-browser/chrome"

    script = (
        "for candidate in " + " ".join(CHROMIUM_DETECT_CANDIDATES) + "; do "
        '[[ -x "$candidate" ]] && { echo "$candidate"; exit 0; }; '
        "done; exit 1"
    )
    result = subprocess.run(
        ["multipass", "exec", cfg.instance_name, "--", "bash", "-lc", script],
        capture_output=True, text=True,
    )
    binary = result.stdout.strip()
    if result.returncode != 0 or not binary:
        die(f"could not detect Chromium binary inside {cfg.instance_name}")
    return binary


def update_local_env(
    runner: Runner,
    cfg: Config,
    ip: str,
    chromium_binary: str,
    provider: str,
) -> None:
    if not cfg.write_local_env:
        return
    env_path = VM_SERVICE_DIR / ".env"

    if not env_path.exists():
        log("Creating local vm-service/.env from .env.example")
        if runner.dry_run:
            print(f"+ cp {VM_SERVICE_DIR / '.env.example'} {env_path}")
        else:
            shutil.copy(VM_SERVICE_DIR / ".env.example", env_path)

    if runner.dry_run:
        print(
            f"+ update {env_path} with VM_PROVIDER={provider} "
            f"VM_INSTANCE_NAME={cfg.instance_name} VM_HOST={ip} "
            f"VM_USER={cfg.vm_user} VM_DEPLOY_PATH={cfg.vm_deploy_path} "
            f"VM_SERVICE_URL=http://{ip}:3000 CHROMIUM_BINARY={chromium_binary}"
        )
        return

    env_file.upsert_value(env_path, "VM_PROVIDER", provider)
    env_file.upsert_value(env_path, "VM_INSTANCE_NAME", cfg.instance_name)
    env_file.upsert_value(env_path, "VM_HOST", ip)
    env_file.upsert_value(env_path, "VM_USER", cfg.vm_user)
    env_file.upsert_value(env_path, "VM_DEPLOY_PATH", cfg.vm_deploy_path)
    env_file.upsert_value(env_path, "VM_SERVICE_URL", f"http://{ip}:3000")
    env_file.upsert_value(env_path, "CHROMIUM_BINARY", chromium_binary)


def deploy_vm_service(runner: Runner) -> None:
    log("Deploying vm-service via deploy_vm.py")
    runner.run([str(SCRIPT_DIR / "deploy_vm.py")])


def run_smoke_test(runner: Runner, cfg: Config, ip: str) -> bool:
    if not cfg.run_smoke_test:
        return True

    url = f"http://{ip}:3000"
    log(f"Running VM smoke test against {url}")

    if runner.dry_run:
        prefix = f"VM_SERVICE_URL={url} "
        if cfg.expect_vpn_connected:
            prefix += f"EXPECT_VPN_CONNECTED={cfg.expect_vpn_connected} "
        print(f"+ {prefix}{shlex.quote(str(SCRIPT_DIR / 'smoke_test.py'))}")
        return True

    smoke_env = {**os.environ, "VM_SERVICE_URL": url}
    if cfg.expect_vpn_connected:
        smoke_env["EXPECT_VPN_CONNECTED"] = cfg.expect_vpn_connected

    for attempt in range(1, 6):
        result = subprocess.run(
            [str(SCRIPT_DIR / "smoke_test.py")], env=smoke_env
        )
        if result.returncode == 0:
            return True
        if attempt < 5:
            warn(f"smoke test failed on attempt {attempt}; retrying in 3s")
            time.sleep(3)

    warn("smoke test did not pass; showing vm-service status")
    subprocess.run([
        "multipass", "exec", cfg.instance_name, "--", "bash", "-lc",
        "sudo systemctl status vm-service --no-pager || true",
    ])
    return False


# --- Main -----------------------------------------------------------------


def main() -> int:
    cfg = make_config()
    runner = Runner(cfg.dry_run)

    require_command("multipass")
    require_command("npm")
    require_command("ssh")

    ensure_instance(runner, cfg)

    ip = get_instance_ip(runner, cfg)
    log(f"Guest IP: {ip}")

    ssh_key_path = find_local_ssh_public_key(cfg.local_ssh_public_key_path)
    log(f"Using local SSH public key: {ssh_key_path}")

    ensure_guest_login_user(runner, cfg, ssh_key_path)
    trust_guest_host_key(runner, ip)
    run_guest_setup(runner, cfg)

    chromium_binary = detect_guest_chromium_binary(runner, cfg)
    log(f"Guest Chromium binary: {chromium_binary}")

    update_local_env(runner, cfg, ip, chromium_binary, "multipass")
    deploy_vm_service(runner)
    verify_passwordless_ssh(runner, cfg, ip)
    update_local_env(runner, cfg, ip, chromium_binary, "ssh")

    smoke_ok = run_smoke_test(runner, cfg, ip)

    print(f"""
Bootstrap complete.

Instance:        {cfg.instance_name}
Guest IP:        {ip}
Guest user:      {cfg.vm_user}
Deploy path:     {cfg.vm_deploy_path}
Chromium binary: {chromium_binary}

Passwordless SSH is enabled for: {cfg.vm_user}@{ip}

If NordVPN or BBC credentials were missing during provisioning, fix them in
vm-service/.env and rerun this script.""")

    return 0 if smoke_ok else 1


if __name__ == "__main__":
    sys.exit(main())
