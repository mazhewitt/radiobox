#!/usr/bin/env bash

log() {
  echo "→ $*"
}

die() {
  echo "Error: $*" >&2
  exit 1
}

require_command() {
  local cmd="$1"
  command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
}

read_env_value() {
  local file="$1"
  local key="$2"

  awk -F= -v key="$key" '$1 == key { sub(/^[^=]*=/, "", $0); print $0; exit }' "$file"
}

append_env_if_set() {
  local file="$1"
  local key="$2"
  local value="$3"

  if [[ -n "$value" ]]; then
    printf '%s=%s\n' "$key" "$value" >> "$file"
  fi
}

load_vm_target_from_env() {
  VM_PROVIDER="${VM_PROVIDER:-}"
  VM_INSTANCE_NAME="${VM_INSTANCE_NAME:-${RADIOBOX_LIMA_INSTANCE_NAME:-${INSTANCE_NAME:-}}}"
  VM_HOST="${VM_HOST:-${RADIOBOX_TARGET_HOST:-${RADIOBOX_LIMA_SSH_HOST:-}}}"
  VM_PORT="${VM_PORT:-${RADIOBOX_TARGET_PORT:-${RADIOBOX_LIMA_SSH_PORT:-}}}"
  VM_USER="${VM_USER:-${RADIOBOX_TARGET_USER:-${RADIOBOX_LIMA_SSH_USER:-${USER:-}}}}"
  VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-${RADIOBOX_TARGET_DEPLOY_PATH:-}}"

  resolve_vm_provider
}

vm_target_is_configured() {
  local candidate_instance
  local candidate_host

  candidate_instance="${VM_INSTANCE_NAME:-${RADIOBOX_LIMA_INSTANCE_NAME:-${INSTANCE_NAME:-}}}"
  candidate_host="${VM_HOST:-${RADIOBOX_TARGET_HOST:-${RADIOBOX_LIMA_SSH_HOST:-}}}"

  [[ -n "$candidate_instance" || -n "$candidate_host" ]]
}

resolve_vm_provider() {
  if [[ -z "${VM_PROVIDER:-}" ]]; then
    if [[ -n "${VM_INSTANCE_NAME:-}" ]]; then
      VM_PROVIDER="lima"
    elif [[ -n "${VM_HOST:-}" ]]; then
      VM_PROVIDER="ssh"
    else
      die "VM_PROVIDER is not set and no VM_INSTANCE_NAME or VM_HOST was provided"
    fi
  fi

  case "$VM_PROVIDER" in
    lima)
      : "${VM_INSTANCE_NAME:?VM_INSTANCE_NAME not set}"
      : "${VM_USER:=ubuntu}"
      require_command limactl
      ;;
    ssh)
      : "${VM_HOST:?VM_HOST not set}"
      : "${VM_USER:?VM_USER not set}"
      : "${VM_PORT:=22}"
      ;;
    *)
      die "VM_PROVIDER must be one of 'lima' or 'ssh' (got '$VM_PROVIDER')"
      ;;
  esac
}

remote_target() {
  printf '%s@%s' "$VM_USER" "$VM_HOST"
}

guest_home_dir() {
  if [[ -n "${VM_DEPLOY_PATH:-}" ]]; then
    dirname "$VM_DEPLOY_PATH"
    return 0
  fi

  printf '/home/%s\n' "$VM_USER"
}

run_remote_ssh() {
  local script="$1"
  ssh -p "$VM_PORT" "$(remote_target)" "bash -lc $(printf '%q' "$script")"
}

run_remote() {
  local script="$1"
  local guest_home
  guest_home="$(guest_home_dir)"

  if [[ "$VM_PROVIDER" == "lima" ]]; then
    limactl shell "$VM_INSTANCE_NAME" -- sudo -H -u "$VM_USER" env HOME="$guest_home" bash -lc "$script"
  else
    run_remote_ssh "$script"
  fi
}

run_remote_root() {
  local script="$1"

  if [[ "$VM_PROVIDER" == "lima" ]]; then
    limactl shell "$VM_INSTANCE_NAME" -- sudo bash -lc "$script"
  else
    ssh -p "$VM_PORT" "$(remote_target)" "sudo bash -lc $(printf '%q' "$script")"
  fi
}

run_remote_with_guest_env() {
  local script="$1"
  run_remote "set -a; if [[ -f '$VM_DEPLOY_PATH/.env' ]]; then source '$VM_DEPLOY_PATH/.env'; fi; set +a; $script"
}

copy_guest_env_file() {
  local source_file="$1"
  local destination_path="$2"
  local owner="$3"
  local staging_dir
  local transfer_path

  if [[ "$VM_PROVIDER" == "lima" ]]; then
    staging_dir="/tmp/radiobox-agent"
    transfer_path="$staging_dir/radiobox-transfer-${RANDOM}-$(basename "$destination_path")"
    run_remote_root "install -d -m 1777 '$staging_dir'"
    limactl copy "$source_file" "$VM_INSTANCE_NAME:$transfer_path"
  else
    staging_dir="$(guest_home_dir)/.cache/radiobox-agent"
    transfer_path="$staging_dir/radiobox-transfer-${RANDOM}-$(basename "$destination_path")"
    run_remote "install -d -m 700 '$staging_dir'"
    scp -P "$VM_PORT" "$source_file" "$(remote_target):$transfer_path"
  fi

  run_remote_root "destination_dir=\$(dirname '$destination_path') && install -d -m 755 -o '$owner' -g '$owner' \"\$destination_dir\" && install -m 600 -o '$owner' -g '$owner' '$transfer_path' '$destination_path' && rm -f '$transfer_path'"
}

best_effort_remote_stop_playback() {
  local resolver_url="${1:-http://127.0.0.1:3000}"

  run_remote_root "python3 - <<'PY'
import json
import time
import urllib.error
import urllib.request

base_url = '${resolver_url}'
stop_request = urllib.request.Request(f'{base_url}/stop', method='POST')

try:
  with urllib.request.urlopen(stop_request, timeout=5) as response:
    response.read()
except Exception:
  pass

state_url = f'{base_url}/state'
for _ in range(20):
  try:
    with urllib.request.urlopen(state_url, timeout=5) as response:
      payload = json.loads(response.read().decode())
  except Exception:
    break

  if payload.get('state') in {'idle', 'stopped'}:
    break

  time.sleep(0.5)
PY" >/dev/null 2>&1 || true
}
