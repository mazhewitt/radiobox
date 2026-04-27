#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ENV_FILE="$REPO_ROOT/vm-service/.env"
PROVISION_SCRIPT="$SCRIPT_DIR/provision-guest.sh"
REMOTE_PROVISION_SCRIPT="/tmp/radiobox-provision-guest.sh"
REMOTE_GLUETUN_ENV="/tmp/radiobox-gluetun.env"
DEFAULT_CHROMIUM_IMAGE_TAG="debian-trixie-$(date +%Y%m%d)"

source "$REPO_ROOT/deploy/lib/remote.sh"

if [[ ! -f "$ENV_FILE" ]]; then
  die "$ENV_FILE not found. Copy vm-service/.env.example and fill in the VM + Gluetun values first. See deploy/satellite/README.md."
fi

if [[ ! -f "$PROVISION_SCRIPT" ]]; then
  die "$PROVISION_SCRIPT not found. Recreate the guest provisioner before running setup."
fi

VM_PROVIDER="$(read_env_value "$ENV_FILE" VM_PROVIDER || true)"
VM_INSTANCE_NAME="$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)"
VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
VM_DEPLOY_PATH="$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)"

resolve_vm_provider

require_satellite_env() {
  local nordlynx_credentials
  local wireguard_key

  nordlynx_credentials="$(read_env_value "$ENV_FILE" NORDLYNX_CREDENTIALS || true)"
  wireguard_key="$(read_env_value "$ENV_FILE" GLUETUN_WIREGUARD_PRIVATE_KEY || true)"

  if [[ -z "$nordlynx_credentials" && -z "$wireguard_key" ]]; then
    die "Set NORDLYNX_CREDENTIALS or GLUETUN_WIREGUARD_PRIVATE_KEY in $ENV_FILE. See deploy/satellite/README.md."
  fi
}

extract_nordlynx_private_key() {
  local credentials_json="$1"

  python3 -c 'import json, sys; raw = sys.argv[1]; start = raw.find("{"); end = raw.rfind("}"); print(json.loads(raw[start:end + 1])["nordlynx_private_key"])' "$credentials_json"
}

build_gluetun_env_file() {
  local tmp
  local key
  local value
  local nordlynx_credentials
  local wireguard_key

  tmp="$(mktemp)"

  nordlynx_credentials="$(read_env_value "$ENV_FILE" NORDLYNX_CREDENTIALS || true)"
  wireguard_key="$(read_env_value "$ENV_FILE" GLUETUN_WIREGUARD_PRIVATE_KEY || true)"

  if [[ -n "$nordlynx_credentials" ]]; then
    wireguard_key="$(extract_nordlynx_private_key "$nordlynx_credentials")"
  fi

  [[ -n "$wireguard_key" ]] || die "Could not derive GLUETUN_WIREGUARD_PRIVATE_KEY from $ENV_FILE"

  printf '%s=%q\n' 'GLUETUN_WIREGUARD_PRIVATE_KEY' "$wireguard_key" >> "$tmp"

  for key in GLUETUN_VPN_COUNTRIES GLUETUN_FIREWALL CHROMIUM_IMAGE_TAG; do
    value="$(read_env_value "$ENV_FILE" "$key" || true)"
    if [[ -n "$value" ]]; then
      printf '%s=%q\n' "$key" "$value" >> "$tmp"
    fi
  done

  if ! grep -q '^GLUETUN_VPN_COUNTRIES=' "$tmp"; then
    printf '%s=%q\n' 'GLUETUN_VPN_COUNTRIES' 'United Kingdom' >> "$tmp"
  fi

  if ! grep -q '^GLUETUN_FIREWALL=' "$tmp"; then
    printf '%s=%q\n' 'GLUETUN_FIREWALL' 'on' >> "$tmp"
  fi

  if ! grep -q '^CHROMIUM_IMAGE_TAG=' "$tmp"; then
    printf '%s=%q\n' 'CHROMIUM_IMAGE_TAG' "$DEFAULT_CHROMIUM_IMAGE_TAG" >> "$tmp"
  fi

  printf '%s\n' "$tmp"
}

copy_guest_provision_script() {
  copy_guest_env_file "$PROVISION_SCRIPT" "$REMOTE_PROVISION_SCRIPT" root
  run_remote_root "chmod 755 '$REMOTE_PROVISION_SCRIPT'"
}

run_guest_provisioner() {
  run_remote_root "bash '$REMOTE_PROVISION_SCRIPT' '$REMOTE_GLUETUN_ENV'"
}

cleanup_guest_temp_files() {
  run_remote_root "rm -f '$REMOTE_PROVISION_SCRIPT' '$REMOTE_GLUETUN_ENV'"
}

verify_guest() {
  if ! bash "$SCRIPT_DIR/verify.sh"; then
    die "BBC network isolation checks failed after provisioning. Inspect radiobox-gluetun.service and rerun deploy/satellite/setup.sh."
  fi
}

require_satellite_env

log "Preparing Gluetun guest env"
guest_env_file="$(build_gluetun_env_file)"
trap 'rm -f "$guest_env_file"' EXIT

log "Copying Gluetun guest env"
copy_guest_env_file "$guest_env_file" "$REMOTE_GLUETUN_ENV" root

log "Copying guest provisioner"
copy_guest_provision_script

log "Running guest provisioner"
run_guest_provisioner

log "Running satellite verification"
verify_guest

log "Cleaning up guest temp files"
cleanup_guest_temp_files

ok() {
  echo "✓ $*"
}

ok "Satellite setup complete"