#!/usr/bin/env python3
"""Build vm-service locally, sync to the guest, and restart the service.

Replaces deploy.sh. Reads vm-service/.env, picks the multipass or ssh
transport, runs the satellite verification probes, then sync + npm install
+ systemd unit refresh + restart.
"""

from __future__ import annotations

import base64
import hashlib
import subprocess
import sys
from pathlib import Path

# Make `deploy._lib` importable regardless of cwd
sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
from deploy._lib import env_file, remote  # noqa: E402

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent.parent
VM_SERVICE_DIR = REPO_ROOT / "vm-service"
ENV_FILE = VM_SERVICE_DIR / ".env"
SATELLITE_VERIFY = REPO_ROOT / "deploy/satellite/verify.sh"

GUEST_ENV_KEYS = (
    "BBC_ID_EMAIL",
    "BBC_ID_PASSWORD",
    "STORAGE_STATE_PATH",
    "BROWSER_BINARY_PATH",
    "CDP_URL",
    "PORT",
    "HOST",
    "CDP_PORT",
    "NORDVPN_ACCESS_TOKEN",
    "NORDVPN_CONNECT_GROUP",
)

GUEST_ENV_DEFAULTS = {
    "STORAGE_STATE_PATH": "bbc-storage-state.json",
    "PORT": "3000",
    "HOST": "0.0.0.0",
    "CDP_PORT": "9222",
}

SYSTEMD_UNIT_TEMPLATE = """\
[Unit]
Description=Radiobox VM browser-control service
After=network.target radiobox-bbc-chromium.service
Wants=radiobox-bbc-chromium.service
StartLimitIntervalSec=300
StartLimitBurst=10

[Service]
Type=simple
KillMode=control-group
User={user}
WorkingDirectory={deploy_path}
ExecStartPre=+/bin/bash -lc 'ss -ltnp "( sport = :3000 )" | awk -F "pid=" '\''/pid=/{split($2,a,","); print a[1]}'\'' | xargs -r kill -9'
ExecStart=/usr/bin/node index.js
Restart=on-failure
RestartSec=5
EnvironmentFile={deploy_path}/.env

[Install]
WantedBy=multi-user.target
"""


def log(msg: str) -> None:
    print(f"→ {msg}")


def die(msg: str) -> None:
    print(f"Error: {msg}", file=sys.stderr)
    sys.exit(1)


def build_guest_env_contents(
    env_path: Path, *, nord_group_default: str = "uk"
) -> str:
    """Build the contents of the guest .env file from the local .env."""
    out: list[tuple[str, str]] = []
    seen: set[str] = set()

    for key in GUEST_ENV_KEYS:
        value = env_file.read_value(env_path, key)
        if value:
            out.append((key, value))
            seen.add(key)

    for key, default in GUEST_ENV_DEFAULTS.items():
        if key not in seen:
            out.append((key, default))
            seen.add(key)

    if "NORDVPN_CONNECT_GROUP" not in seen:
        out.append(("NORDVPN_CONNECT_GROUP", nord_group_default))

    return "".join(f"{k}={v}\n" for k, v in out)


def md5_file(path: Path) -> str:
    return hashlib.md5(path.read_bytes()).hexdigest()


def verify_network_isolation() -> None:
    log("Checking BBC network isolation foundation...")
    result = subprocess.run(["bash", str(SATELLITE_VERIFY)])
    if result.returncode != 0:
        die(
            "BBC network isolation checks failed. Run deploy/satellite/setup.sh "
            "to provision the Gluetun-backed bbc netns before deploying vm-service."
        )


def sync_payload(target: remote.VMTarget, deploy_path: str) -> None:
    if target.provider == "multipass":
        log("Syncing payload via Multipass transfer...")
        remote.run_remote(
            target,
            "rm -rf /tmp/dist /tmp/package.json /tmp/package-lock.json && "
            f"install -d -m 755 -o '{target.user}' -g '{target.user}' '{deploy_path}'",
            as_root=True,
        )
        remote.copy_to_guest(
            target, VM_SERVICE_DIR / "dist", "/tmp/", recursive=True
        )
        remote.copy_to_guest(
            target, VM_SERVICE_DIR / "package.json", "/tmp/package.json"
        )
        remote.copy_to_guest(
            target,
            VM_SERVICE_DIR / "package-lock.json",
            "/tmp/package-lock.json",
        )
        remote.run_remote(
            target,
            f"cp -R /tmp/dist/. '{deploy_path}/' && "
            f"cp /tmp/package.json /tmp/package-lock.json '{deploy_path}/' && "
            f"chown -R '{target.user}:{target.user}' '{deploy_path}' && "
            "rm -rf /tmp/dist /tmp/package.json /tmp/package-lock.json",
            as_root=True,
        )
        return

    log("Syncing payload via SSH...")
    host_arg = remote.build_remote_target(target)
    has_rsync = (
        remote.run_remote(
            target, "command -v rsync >/dev/null 2>&1", check=False
        ).returncode
        == 0
    )

    if has_rsync:
        subprocess.run(
            [
                "rsync", "-az", "--delete",
                "--exclude=.env",
                "--exclude=vm-service.log",
                "--exclude=bbc-storage-state.json",
                "--exclude=node_modules",
                str(VM_SERVICE_DIR / "dist") + "/",
                str(VM_SERVICE_DIR / "package.json"),
                str(VM_SERVICE_DIR / "package-lock.json"),
                f"{host_arg}:{deploy_path}/",
            ],
            check=True,
        )
        return

    log("rsync not found on guest — falling back to scp...")
    remote.run_remote(target, f"mkdir -p '{deploy_path}'")
    dist_files = sorted(str(p) for p in (VM_SERVICE_DIR / "dist").glob("*"))
    subprocess.run(
        ["scp", "-rq", *dist_files,
         str(VM_SERVICE_DIR / "package.json"),
         str(VM_SERVICE_DIR / "package-lock.json"),
         f"{host_arg}:{deploy_path}/"],
        check=True,
    )


def install_dependencies_if_needed(
    target: remote.VMTarget, deploy_path: str
) -> None:
    local_hash = md5_file(VM_SERVICE_DIR / "package-lock.json")

    remote_hash_result = remote.run_remote(
        target,
        f"md5sum '{deploy_path}/package-lock.json' 2>/dev/null | cut -d' ' -f1",
        check=False,
        capture_output=True,
    )
    remote_hash = (remote_hash_result.stdout or "").strip()

    has_modules_result = remote.run_remote(
        target,
        f"[[ -d '{deploy_path}/node_modules' ]] && echo yes || echo no",
        capture_output=True,
    )
    has_modules = (has_modules_result.stdout or "").strip() == "yes"

    if local_hash != remote_hash or not has_modules:
        log("Dependencies changed — running npm install on the guest...")
        remote.run_remote(
            target,
            f"cd '{deploy_path}' && npm install --production --ignore-scripts",
        )
    else:
        log("Dependencies unchanged — skipping npm install.")


def refresh_systemd_unit(target: remote.VMTarget, deploy_path: str) -> None:
    log("Refreshing vm-service systemd unit...")
    unit_text = SYSTEMD_UNIT_TEMPLATE.format(
        user=target.user, deploy_path=deploy_path
    )
    encoded = base64.b64encode(unit_text.encode()).decode()
    script = (
        f"echo '{encoded}' | base64 -d > /etc/systemd/system/vm-service.service && "
        "systemctl daemon-reload && "
        "systemctl enable vm-service >/dev/null"
    )
    remote.run_remote(target, script, as_root=True)


def prepare_browser_runtime(target: remote.VMTarget) -> None:
    log("Preparing Chromium CDP runtime...")
    remote.run_remote(
        target,
        "systemctl stop vm-service >/dev/null 2>&1 || true",
        as_root=True,
    )
    remote.run_remote(
        target,
        "systemctl enable radiobox-bbc-chromium.service >/dev/null",
        as_root=True,
    )
    remote.run_remote(
        target,
        "systemctl restart radiobox-bbc-chromium.service",
        as_root=True,
    )
    remote.run_remote(
        target,
        "for _ in $(seq 1 30); do "
        "curl -sf http://127.0.0.1:9222/json/version >/dev/null && exit 0; "
        "sleep 1; "
        "done; "
        "journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager >&2; "
        "exit 1",
        as_root=True,
    )


def restart_service(target: remote.VMTarget) -> None:
    log("Restarting vm-service...")
    remote.run_remote(target, "sudo systemctl restart vm-service")


def main() -> int:
    if not ENV_FILE.exists():
        die(f"{ENV_FILE} not found. Copy .env.example and fill in values.")

    deploy_path = env_file.read_value(ENV_FILE, "VM_DEPLOY_PATH")
    if not deploy_path:
        die("VM_DEPLOY_PATH not set in .env")

    nord_group = env_file.read_value(ENV_FILE, "NORDVPN_CONNECT_GROUP") or "uk"

    target = remote.resolve_target(
        provider=env_file.read_value(ENV_FILE, "VM_PROVIDER"),
        instance_name=env_file.read_value(ENV_FILE, "VM_INSTANCE_NAME"),
        host=env_file.read_value(ENV_FILE, "VM_HOST"),
        user=env_file.read_value(ENV_FILE, "VM_USER"),
        deploy_path=deploy_path,
    )

    log(f"Deploy provider: {target.provider}")
    if target.provider == "multipass":
        log(f"Multipass instance: {target.instance_name}")
    else:
        log(f"SSH target: {remote.build_remote_target(target)}")

    verify_network_isolation()

    log("Syncing guest environment...")
    guest_env = build_guest_env_contents(ENV_FILE, nord_group_default=nord_group)
    remote.install_file_on_guest(
        target, guest_env, f"{deploy_path}/.env", target.user
    )

    log("Building TypeScript...")
    subprocess.run(["npm", "run", "build"], cwd=VM_SERVICE_DIR, check=True)

    sync_payload(target, deploy_path)
    install_dependencies_if_needed(target, deploy_path)
    refresh_systemd_unit(target, deploy_path)
    prepare_browser_runtime(target)
    restart_service(target)

    if target.provider == "multipass":
        log(f"Deployed to Multipass instance '{target.instance_name}:{deploy_path}'")
    else:
        log(f"Deployed to {remote.build_remote_target(target)}:{deploy_path}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
