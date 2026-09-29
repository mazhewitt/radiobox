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

# ── Environment reachability helpers ────────────────────────────────────────
# `.scratch/vm-test-suite-gaps/01-env-failures-misreport.md`: when the guest's
# DHCP lease moves and VM_HOST goes stale, probes that assert UNREACHABILITY
# (CDP not on the LAN, Piper loopback-only) pass without testing anything, and
# an unreachable dev ASR turns a graceful skip in one script into a bare
# `make: *** [test-all] Error 1` in another. Both checks live here so every
# caller interprets the environment the same way.

# Does `host` resolve and accept a TCP connection on `port`? Silent; 0/1.
guest_answers() {
  local host="$1"
  local port="$2"

  python3 -c 'import socket,sys; socket.gethostbyname(sys.argv[1])' "$host" >/dev/null 2>&1 || return 2
  command -v nc >/dev/null 2>&1 || return 1
  nc -z -w 3 "$host" "$port" >/dev/null 2>&1 || return 1
}

# Same check, but explains itself. Use before any probe that would otherwise
# interpret an unreachable host as a passing negative assertion.
require_guest_answers() {
  local host="$1"
  local port="$2"
  local status=0

  guest_answers "$host" "$port" || status=$?
  case "$status" in
    0)
      return 0
      ;;
    2)
      echo "VM_HOST=${host} does not resolve — the guest may have changed IP" >&2
      ;;
    *)
      echo "VM_HOST=${host} does not answer on :${port} — the guest may have changed IP" >&2
      ;;
  esac

  return 1
}

# Is the configured ASR backend reachable FROM THE GUEST? ASR is mandatory on
# the /listen path (post `remove-voice-intent-audio-path`), so a fixture host
# that cannot reach it never reaches `state=playing`. Silent. Returns 0 when
# the guest can TCP-connect to it, 1 when it cannot, and 2 when the URL is
# empty or unparseable. RADIOBOX_ASR_URL is mandatory on every host (the
# orchestrator refuses to start without it), so an empty URL here is never
# "ASR not configured" — it means `remote_asr_url` could not read it (ssh to
# the guest failed, env file missing). Callers must treat 2 as "guest state
# unknown", never as reachable.
asr_reachable() {
  local asr_url="${1:-}"
  local asr_host_port asr_host asr_port

  [[ -n "$asr_url" ]] || return 2

  asr_host_port="$(printf '%s' "$asr_url" | sed -E 's#^https?://##; s#/.*##')"
  asr_host="${asr_host_port%:*}"
  asr_port="${asr_host_port##*:}"
  [[ -n "$asr_host" && -n "$asr_port" && "$asr_host" != "$asr_port" ]] || return 2

  run_remote_root "command -v nc >/dev/null 2>&1 && nc -z -w 3 '$asr_host' '$asr_port'" >/dev/null 2>&1
}

# RADIOBOX_ASR_URL as the deployed orchestrator sees it.
remote_asr_url() {
  run_remote_root "awk -F= -v key='RADIOBOX_ASR_URL' '\$1 == key { sub(/^[^=]*=/, \"\", \$0); print \$0; exit }' /etc/radiobox/orchestrator.env" 2>/dev/null | tr -d '\r\n'
}

# ── Verify manifest (11-B) ──────────────────────────────────────────────────
# The host's unit list, health URLs, ports and XVF USB id are rendered from
# group_vars by env_rendering (verify-manifest.env.j2). verify.sh and
# health-check.sh read them from the target; there is deliberately NO fallback
# list here — an absent manifest means the target was not deployed by the
# current playbook, so fail loudly instead of checking a guessed set.
VERIFY_MANIFEST_PATH="/etc/radiobox/verify-manifest.env"
VERIFY_MANIFEST_KEYS=(
  VERIFY_UNITS RESOLVER_PORT BBC_CDP_PORT WAKEWORD_HEALTH_PORT
  GLUETUN_HEALTH_PORT XVF_USB_ID GLUETUN_HEALTH_URL ORCHESTRATOR_HEALTH_URL
  RESOLVER_HEALTH_URL PIPER_HEALTH_URL WAKEWORD_HEALTH_URL AIRPLAY_STATUS_URL
)

load_verify_manifest() {
  local body line key value known missing=()

  for known in "${VERIFY_MANIFEST_KEYS[@]}"; do
    printf -v "$known" '%s' ""
  done

  body="$(run_remote_root "cat '${VERIFY_MANIFEST_PATH}'" 2>/dev/null)" || body=""
  if [[ -z "${body//[[:space:]]/}" ]]; then
    echo "Error: verify manifest ${VERIFY_MANIFEST_PATH} is missing or empty on the target — redeploy (env_rendering renders it); refusing to guess a unit/port list" >&2
    return 1
  fi

  while IFS= read -r line; do
    line="${line%$'\r'}"
    [[ -z "$line" || "$line" == \#* || "$line" != *=* ]] && continue
    key="${line%%=*}"
    value="${line#*=}"
    for known in "${VERIFY_MANIFEST_KEYS[@]}"; do
      if [[ "$key" == "$known" ]]; then
        printf -v "$key" '%s' "$value"
        break
      fi
    done
  done <<< "$body"

  for known in "${VERIFY_MANIFEST_KEYS[@]}"; do
    [[ -n "${!known:-}" ]] || missing+=("$known")
  done
  if (( ${#missing[@]} > 0 )); then
    echo "Error: verify manifest ${VERIFY_MANIFEST_PATH} lacks ${missing[*]} — redeploy so env_rendering re-renders it" >&2
    return 1
  fi
}

# Is `unit` (without .service) in this host's manifest unit list?
verify_manifest_has_unit() {
  local unit="${1%.service}"
  [[ " ${VERIFY_UNITS:-} " == *" ${unit} "* ]]
}
