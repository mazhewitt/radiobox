from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Callable, Mapping


REPO_ROOT = Path(__file__).resolve().parents[2]
DEFAULT_ENV_FILE = REPO_ROOT / "resolver/.env"
DEFAULT_SOPS_FILE = REPO_ROOT / "deploy/ansible/inventory/group_vars/laptop_vms.sops.yml"
DEFAULT_HOST_VARS_FILE = REPO_ROOT / "deploy/ansible/inventory/host_vars/radiobox-lima.yml"
DEFAULT_AGE_KEY_FILE = Path.home() / ".config/sops/age/keys.txt"

SECRET_ENV_TO_INVENTORY = {
    "BBC_ID_EMAIL": "bbc_id_email",
    "BBC_ID_PASSWORD": "bbc_id_password",
    "NORDVPN_ACCESS_TOKEN": "nordvpn_access_token",
}

HOST_ENV_TO_INVENTORY = {
    "PORT": "resolver_port",
    "HOST": "resolver_host",
    "CDP_PORT": "bbc_cdp_port",
    "STORAGE_STATE_PATH": "resolver_storage_state_path",
    "CHROMIUM_BINARY": "browser_binary_path",
    "BROWSER_BINARY_PATH": "browser_binary_path",
    "GLUETUN_VPN_COUNTRIES": "gluetun_vpn_countries",
    "GLUETUN_FIREWALL": "gluetun_firewall",
    "GLUETUN_FIREWALL_INPUT_PORTS": "gluetun_firewall_input_ports",
    "NORDVPN_CONNECT_GROUP": "nordvpn_connect_group",
    "OLLAMA_BASE_URL": "ollama_base_url",
    "RESOLVER_URL_FOR_ORCHESTRATOR": "resolver_url_for_orchestrator",
    "CHROMIUM_IMAGE_TAG": "chromium_image_tag",
    "RESOLVER_IMAGE_TAG": "resolver_image_tag",
    "ORCHESTRATOR_IMAGE_TAG": "orchestrator_image_tag",
    "PIPER_IMAGE_TAG": "piper_image_tag",
    "WAKEWORD_IMAGE_TAG": "wakeword_image_tag",
    "RADIOBOX_WAKE_ENABLED": "wake_enabled",
    "RADIOBOX_WAKE_CAPTURE_DEVICE": "wake_capture_device",
    "RADIOBOX_WAKE_CAPTURE_MS": "wake_capture_ms",
    "RADIOBOX_WAKE_MODEL": "wake_model",
    "RADIOBOX_WAKE_INPUT": "wake_input",
    "RADIOBOX_WAKE_FIXTURE_PATH": "wake_fixture_path",
    "RADIOBOX_WAKE_STOP_FIXTURE_PATH": "wake_stop_fixture_path",
    "RADIOBOX_WAKE_EARCON_DEVICE": "wake_earcon_device",
    "RADIOBOX_WAKE_CONFIDENCE": "wake_confidence",
    "RADIOBOX_TTS_URL": "tts_url",
    "RADIOBOX_TTS_ENABLED": "tts_enabled",
    "RADIOBOX_TTS_TIMEOUT_SECS": "tts_timeout_secs",
    "RADIOBOX_AUDIO_OUT": "radiobox_audio_out",
    "RUST_LOG": "rust_log",
}

LEGACY_ONLY_KEYS = {
    "RESOLVER_URL",
    "OLLAMA_LAN_BRIDGE_ENABLED",
    "OLLAMA_LAN_BRIDGE_PORT",
    "OLLAMA_LAN_BRIDGE_TARGET_URL",
    "VM_PROVIDER",
    "VM_INSTANCE_NAME",
    "VM_HOST",
    "VM_USER",
    "VM_DEPLOY_PATH",
    "NORDLYNX_CREDENTIALS",
}

RunCommand = Callable[[list[str], str], None]


@dataclass(frozen=True)
class MigrationPlan:
    encrypted_updates: dict[str, str]
    host_updates: dict[str, str]
    skipped_env_keys: list[str]


def read_legacy_env(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for raw_line in path.read_text().splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        key, sep, value = line.partition("=")
        if not sep:
            continue
        key = key.strip()
        if key in values:
            continue
        values[key] = value.strip()
    return values


def extract_wireguard_private_key(env: Mapping[str, str]) -> str | None:
    direct_key = env.get("GLUETUN_WIREGUARD_PRIVATE_KEY", "").strip()
    if direct_key:
        return direct_key

    encoded_credentials = env.get("NORDLYNX_CREDENTIALS", "").strip()
    if not encoded_credentials:
        return None

    try:
        parsed = json.loads(encoded_credentials)
    except json.JSONDecodeError as exc:
        raise ValueError("NORDLYNX_CREDENTIALS did not contain valid JSON") from exc

    derived_key = str(parsed.get("nordlynx_private_key", "")).strip()
    if not derived_key:
        raise ValueError(
            "NORDLYNX_CREDENTIALS did not contain a usable nordlynx_private_key"
        )
    return derived_key


def build_migration_plan(env: Mapping[str, str]) -> MigrationPlan:
    encrypted_updates: dict[str, str] = {}
    host_updates: dict[str, str] = {}
    consumed_env_keys: set[str] = set()

    wireguard_private_key = extract_wireguard_private_key(env)
    if wireguard_private_key:
        encrypted_updates["gluetun_wireguard_private_key"] = wireguard_private_key
        if env.get("GLUETUN_WIREGUARD_PRIVATE_KEY", "").strip():
            consumed_env_keys.add("GLUETUN_WIREGUARD_PRIVATE_KEY")
        elif env.get("NORDLYNX_CREDENTIALS", "").strip():
            consumed_env_keys.add("NORDLYNX_CREDENTIALS")

    for env_key, inventory_key in SECRET_ENV_TO_INVENTORY.items():
        value = env.get(env_key, "").strip()
        if not value:
            continue
        encrypted_updates[inventory_key] = value
        consumed_env_keys.add(env_key)

    for env_key, inventory_key in HOST_ENV_TO_INVENTORY.items():
        value = env.get(env_key, "").strip()
        if not value:
            continue
        host_updates[inventory_key] = value
        consumed_env_keys.add(env_key)

    skipped_env_keys = sorted(
        key
        for key, value in env.items()
        if value.strip() and key not in consumed_env_keys and key in LEGACY_ONLY_KEYS
    )

    return MigrationPlan(
        encrypted_updates=encrypted_updates,
        host_updates=host_updates,
        skipped_env_keys=skipped_env_keys,
    )


def yaml_quote(value: str) -> str:
    return json.dumps(value)


def update_top_level_scalar_file(path: Path, updates: Mapping[str, str]) -> None:
    if not updates:
        return

    lines = path.read_text().splitlines() if path.exists() else ["---"]
    if not lines:
        lines = ["---"]

    seen: set[str] = set()
    updated_lines = lines[:]
    for index, line in enumerate(updated_lines):
        if line.startswith((" ", "\t")):
            continue
        for key, value in updates.items():
            if line.startswith(f"{key}:"):
                updated_lines[index] = f"{key}: {yaml_quote(value)}"
                seen.add(key)
                break

    for key, value in updates.items():
        if key not in seen:
            updated_lines.append(f"{key}: {yaml_quote(value)}")

    path.write_text("\n".join(updated_lines) + "\n")


def run_sops_command(command: list[str], stdin_text: str) -> None:
    env = os.environ.copy()
    if DEFAULT_AGE_KEY_FILE.exists() and "SOPS_AGE_KEY_FILE" not in env:
        env["SOPS_AGE_KEY_FILE"] = str(DEFAULT_AGE_KEY_FILE)

    try:
        subprocess.run(
            command,
            input=stdin_text,
            text=True,
            check=True,
            capture_output=True,
            env=env,
        )
    except subprocess.CalledProcessError as exc:
        message = (exc.stderr or exc.stdout or str(exc)).strip()
        raise RuntimeError(f"sops update failed: {message}") from exc


def apply_sops_updates(
    path: Path,
    updates: Mapping[str, str],
    *,
    run_command: RunCommand = run_sops_command,
) -> None:
    for key, value in sorted(updates.items()):
        run_command(
            [
                "sops",
                "-i",
                "set",
                "--input-type",
                "yaml",
                "--output-type",
                "yaml",
                "--value-stdin",
                "--idempotent",
                str(path),
                f'["{key}"]',
            ],
            json.dumps(value),
        )


def format_summary(plan: MigrationPlan) -> str:
    lines = []
    if plan.encrypted_updates:
        encrypted_keys = ", ".join(sorted(plan.encrypted_updates))
        lines.append(f"Encrypted updates: {encrypted_keys}")
    if plan.host_updates:
        host_keys = ", ".join(sorted(plan.host_updates))
        lines.append(f"Host-var updates: {host_keys}")
    if plan.skipped_env_keys:
        skipped_keys = ", ".join(plan.skipped_env_keys)
        lines.append(f"Skipped legacy-only keys: {skipped_keys}")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description=(
            "Migrate legacy resolver/.env values into the current Ansible inventory. "
            "Secrets are written into the encrypted laptop_vms.sops.yml file via sops; "
            "non-secret per-target overrides are written into host_vars/radiobox-lima.yml."
        )
    )
    parser.add_argument(
        "--env-file",
        type=Path,
        default=DEFAULT_ENV_FILE,
        help=f"Legacy .env file to read (default: {DEFAULT_ENV_FILE})",
    )
    parser.add_argument(
        "--sops-file",
        type=Path,
        default=DEFAULT_SOPS_FILE,
        help=f"Encrypted SOPS inventory file to update (default: {DEFAULT_SOPS_FILE})",
    )
    parser.add_argument(
        "--host-vars-file",
        type=Path,
        default=DEFAULT_HOST_VARS_FILE,
        help=f"Plain YAML host vars file to update (default: {DEFAULT_HOST_VARS_FILE})",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Show what would be migrated without changing any files.",
    )
    args = parser.parse_args(argv)

    if not args.env_file.exists():
        parser.error(f"Legacy env file not found: {args.env_file}")

    legacy_env = read_legacy_env(args.env_file)
    plan = build_migration_plan(legacy_env)
    if not plan.encrypted_updates and not plan.host_updates:
        print("No migratable values found in the legacy env file.")
        return 1

    print(format_summary(plan))
    if args.dry_run:
        return 0

    try:
        if plan.encrypted_updates:
            apply_sops_updates(args.sops_file, plan.encrypted_updates)
        if plan.host_updates:
            update_top_level_scalar_file(args.host_vars_file, plan.host_updates)
    except RuntimeError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1

    print(f"Updated {args.sops_file}")
    print(f"Updated {args.host_vars_file}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())