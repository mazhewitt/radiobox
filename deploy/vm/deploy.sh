#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
VM_SERVICE_DIR="$REPO_ROOT/vm-service"
ENV_FILE="$VM_SERVICE_DIR/.env"

source "$SCRIPT_DIR/../lib/remote.sh"

if [[ ! -f "$ENV_FILE" ]]; then
  echo "Error: $ENV_FILE not found. Copy .env.example and fill in values." >&2
  exit 1
fi

VM_PROVIDER="$(read_env_value "$ENV_FILE" VM_PROVIDER || true)"
VM_INSTANCE_NAME="$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)"
VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
VM_DEPLOY_PATH="$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)"
GUEST_ENV_TMP=""

: "${VM_DEPLOY_PATH:?VM_DEPLOY_PATH not set in .env}"

resolve_vm_provider

build_guest_env_file() {
  local tmp
  local key
  local value

  tmp="$(mktemp)"

  for key in BBC_ID_EMAIL BBC_ID_PASSWORD STORAGE_STATE_PATH BROWSER_BINARY_PATH CDP_URL PORT HOST CDP_PORT; do
    value="$(read_env_value "$ENV_FILE" "$key" || true)"
    append_env_if_set "$tmp" "$key" "$value"
  done

  if ! grep -q '^STORAGE_STATE_PATH=' "$tmp"; then
    echo 'STORAGE_STATE_PATH=/app/bbc-storage-state.json' >> "$tmp"
  fi
  if ! grep -q '^CDP_URL=' "$tmp"; then
    echo 'CDP_URL=http://127.0.0.1:9222' >> "$tmp"
  fi
  if ! grep -q '^PORT=' "$tmp"; then
    echo 'PORT=3000' >> "$tmp"
  fi
  if ! grep -q '^HOST=' "$tmp"; then
    echo 'HOST=0.0.0.0' >> "$tmp"
  fi
  if ! grep -q '^CDP_PORT=' "$tmp"; then
    echo 'CDP_PORT=9222' >> "$tmp"
  fi

  printf '%s\n' "$tmp"
}

verify_network_isolation() {
  log "Checking BBC network isolation foundation..."

  if ! bash "$REPO_ROOT/deploy/satellite/verify.sh"; then
    die "BBC network isolation checks failed. Run deploy/satellite/setup.sh to provision the Gluetun-backed Quadlet services before deploying vm-service."
  fi
}

sync_guest_env() {
  log "Syncing guest environment..."
  GUEST_ENV_TMP="$(build_guest_env_file)"
  trap '[[ -n "${GUEST_ENV_TMP:-}" ]] && rm -f "$GUEST_ENV_TMP"' EXIT
  copy_guest_env_file "$GUEST_ENV_TMP" "/etc/radiobox/vm-service.env" root
  run_remote_root "chmod 640 /etc/radiobox/vm-service.env"
}

build_and_push_vm_service_image() {
  log "Building and shipping vm-service image..."
  bash "$REPO_ROOT/deploy/satellite/build-and-push-vm-service.sh"
}

restart_vm_service() {
  log "Restarting radiobox-vm-service.service..."
  run_remote_root "systemctl restart radiobox-vm-service.service"
}

wait_for_vm_service_health() {
  local health_url

  : "${VM_HOST:?VM_HOST not set in .env}"
  health_url="http://${VM_HOST}:3000/health"

  for _ in $(seq 1 30); do
    if curl -fsS --max-time 5 "$health_url" >/dev/null; then
      log "vm-service /health is reachable at $health_url"
      return 0
    fi
    sleep 1
  done

  run_remote_root "journalctl -u radiobox-vm-service.service -n 50 --no-pager" >&2 || true
  run_remote_root "podman logs radiobox-vm-service" >&2 || true
  die "radiobox-vm-service.service did not make /health reachable at $health_url"
}

log "Deploy provider: $VM_PROVIDER"
if [[ "$VM_PROVIDER" == "multipass" ]]; then
  log "Multipass instance: $VM_INSTANCE_NAME"
else
  log "SSH target: $(remote_target)"
fi

verify_network_isolation
sync_guest_env
build_and_push_vm_service_image
restart_vm_service
wait_for_vm_service_health

if [[ "$VM_PROVIDER" == "multipass" ]]; then
  log "Deployed to Multipass instance '$VM_INSTANCE_NAME'"
else
  log "Deployed to $(remote_target)"
fi
