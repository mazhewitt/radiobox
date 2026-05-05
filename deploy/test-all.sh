#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

MODE="${1:-all}"
LIMA_INSTANCE_NAME="${LIMA_INSTANCE_NAME:-radiobox-test-harness-lima}"
LIMA_VM_USER="${LIMA_VM_USER:-${USER}}"
LIMA_VM_TYPE="${LIMA_VM_TYPE:-vz}"
LIMA_VM_MEMORY_GIB="${LIMA_VM_MEMORY_GIB:-8}"
LIMA_KEEP_INSTANCE="${LIMA_KEEP_INSTANCE:-0}"
LIMA_REBUILD_IMAGES="${LIMA_REBUILD_IMAGES:-resolver,orchestrator,piper,wakeword}"
LIMA_RESOLVER_HOST_PORT="${LIMA_RESOLVER_HOST_PORT:-13000}"
SKIP_UTM_E2E="${SKIP_UTM_E2E:-0}"
RADIOBOX_TEST_OLLAMA_URL="${RADIOBOX_TEST_OLLAMA_URL:-http://host.lima.internal:11434}"
RADIOBOX_TEST_EXTRA_VARS_FILE="${RADIOBOX_TEST_EXTRA_VARS_FILE:-}"

LIMA_CLEANUP_NEEDED=0
LIMA_RESOLVER_TUNNEL_PID=""
TEMP_EXTRA_VARS_FILE=""

ok() {
  echo "✓ $*"
}

section() {
  printf '\n==> %s\n' "$*"
}

log() {
  echo "→ $*"
}

die() {
  echo "Error: $*" >&2
  exit 1
}

is_truthy() {
  case "${1:-}" in
    1|true|TRUE|yes|YES|on|ON)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

require_command() {
  local cmd="$1"
  command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
}

validate_lima_instance_name() {
  if is_truthy "${ALLOW_CUSTOM_LIMA_CLEANUP:-0}"; then
    return 0
  fi

  case "$LIMA_INSTANCE_NAME" in
    radiobox-test-*|radiobox-lima-test-*|radiobox-test-harness-lima)
      return 0
      ;;
    *)
      die "Refusing to run disposable Lima tests with LIMA_INSTANCE_NAME='$LIMA_INSTANCE_NAME'. Use a radiobox-test-* name or set ALLOW_CUSTOM_LIMA_CLEANUP=1."
      ;;
  esac
}

lima_instance_status() {
  limactl list --format '{{.Name}} {{.Status}}' | awk -v name="$LIMA_INSTANCE_NAME" '$1 == name { print $2; exit }'
}

yaml_quote() {
  printf "%s" "$1" | sed "s/'/''/g; 1s/^/'/; \$s/\$/'/"
}

append_yaml_var() {
  local file="$1"
  local key="$2"
  local value="$3"

  printf '%s: %s\n' "$key" "$(yaml_quote "$value")" >> "$file"
}

build_ansible_extra_vars_file() {
  local file
  file="$(mktemp)"
  : > "$file"

  append_yaml_var "$file" "ollama_base_url" "$RADIOBOX_TEST_OLLAMA_URL"
  append_yaml_var "$file" "wake_enabled" "false"

  [[ -n "${NORDVPN_OPENVPN_USER:-}" ]] && append_yaml_var "$file" "nordvpn_openvpn_user" "$NORDVPN_OPENVPN_USER"
  [[ -n "${NORDVPN_OPENVPN_PASSWORD:-}" ]] && append_yaml_var "$file" "nordvpn_openvpn_password" "$NORDVPN_OPENVPN_PASSWORD"
  [[ -n "${GLUETUN_OPENVPN_CONFIG_FILENAME:-}" ]] && append_yaml_var "$file" "gluetun_openvpn_config_filename" "$GLUETUN_OPENVPN_CONFIG_FILENAME"
  [[ -n "${GLUETUN_FIREWALL:-}" ]] && append_yaml_var "$file" "gluetun_firewall" "$GLUETUN_FIREWALL"
  [[ -n "${GLUETUN_FIREWALL_INPUT_PORTS:-}" ]] && append_yaml_var "$file" "gluetun_firewall_input_ports" "$GLUETUN_FIREWALL_INPUT_PORTS"
  [[ -n "${BBC_ID_EMAIL:-}" ]] && append_yaml_var "$file" "bbc_id_email" "$BBC_ID_EMAIL"
  [[ -n "${BBC_ID_PASSWORD:-}" ]] && append_yaml_var "$file" "bbc_id_password" "$BBC_ID_PASSWORD"
  [[ -n "${RESOLVER_URL_FOR_ORCHESTRATOR:-}" ]] && append_yaml_var "$file" "resolver_url_for_orchestrator" "$RESOLVER_URL_FOR_ORCHESTRATOR"

  TEMP_EXTRA_VARS_FILE="$file"
}

ansible_extra_args() {
  local args=()

  if [[ -n "$RADIOBOX_TEST_EXTRA_VARS_FILE" ]]; then
    args+=("-e" "@$RADIOBOX_TEST_EXTRA_VARS_FILE")
  fi

  if [[ -n "$TEMP_EXTRA_VARS_FILE" ]]; then
    args+=("-e" "@$TEMP_EXTRA_VARS_FILE")
  fi

  printf '%s\n' "${args[@]}"
}

run_ansible_playbook() {
  local playbook="$1"
  shift
  local -a args=("$@")

  (
    cd "$REPO_ROOT/deploy/ansible"
    ANSIBLE_CONFIG=ansible.cfg ansible-playbook "$playbook" "${args[@]}"
  )
}

clear_requested_image_archives() {
  local cache_dir="$REPO_ROOT/.cache/radiobox/images"
  local item

  mkdir -p "$cache_dir"
  IFS=',' read -ra items <<< "$LIMA_REBUILD_IMAGES"
  for item in "${items[@]}"; do
    item="${item//[[:space:]]/}"
    case "$item" in
      all)
        rm -f "$cache_dir"/*.tar
        ok "cleared all cached image archives"
        return 0
        ;;
      chromium)
        rm -f "$cache_dir"/radiobox-bbc-chromium-*.tar
        ;;
      resolver)
        rm -f "$cache_dir"/radiobox-resolver-*.tar
        ;;
      orchestrator)
        rm -f "$cache_dir"/radiobox-orchestrator-*.tar
        ;;
      piper)
        rm -f "$cache_dir"/radiobox-piper-*.tar
        ;;
      wakeword)
        rm -f "$cache_dir"/radiobox-wakeword-*.tar
        ;;
      '')
        ;;
      *)
        die "Unsupported REBUILD/LIMA_REBUILD_IMAGES entry '$item'. Use chromium,resolver,orchestrator,piper,wakeword, or all."
        ;;
    esac
  done
}

resolve_lima_ssh_endpoint() {
  python3 - <<'PY' "$REPO_ROOT" "$LIMA_INSTANCE_NAME"
import sys
from pathlib import Path

repo_root = Path(sys.argv[1])
instance_name = sys.argv[2]
sys.path.insert(0, str(repo_root))
from deploy._lib import lima  # noqa: E402

address = lima.instance_ssh_address(instance_name)
if not address:
    raise SystemExit(1)
host, port = address.split(':', 1)
print(host)
print(port)
PY
}

start_lima_resolver_tunnel() {
  local resolver_url="http://127.0.0.1:$LIMA_RESOLVER_HOST_PORT"

  require_command ssh
  require_command curl

  ssh -o StrictHostKeyChecking=accept-new \
    -o ExitOnForwardFailure=yes \
    -p "$RADIOBOX_LIMA_SSH_PORT" \
    -N \
    -L "127.0.0.1:${LIMA_RESOLVER_HOST_PORT}:127.0.0.1:3000" \
    "$RADIOBOX_LIMA_SSH_USER@$RADIOBOX_LIMA_SSH_HOST" >/dev/null 2>&1 &
  LIMA_RESOLVER_TUNNEL_PID=$!

  for _ in $(seq 1 20); do
    if curl -fsS --max-time 2 "$resolver_url/health" >/dev/null 2>&1; then
      ok "Lima resolver tunnel is serving $resolver_url"
      return 0
    fi
    if ! kill -0 "$LIMA_RESOLVER_TUNNEL_PID" >/dev/null 2>&1; then
      die "Lima resolver tunnel exited before $resolver_url became reachable."
    fi
    sleep 1
  done

  die "Timed out waiting for Lima resolver tunnel at $resolver_url."
}

stop_lima_resolver_tunnel() {
  if [[ -n "$LIMA_RESOLVER_TUNNEL_PID" ]]; then
    kill "$LIMA_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    wait "$LIMA_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    LIMA_RESOLVER_TUNNEL_PID=""
  fi
}

cleanup_temp_files() {
  [[ -n "$TEMP_EXTRA_VARS_FILE" ]] && rm -f "$TEMP_EXTRA_VARS_FILE"
  TEMP_EXTRA_VARS_FILE=""
}

cleanup_lima() {
  local rc=$?

  stop_lima_resolver_tunnel
  cleanup_temp_files

  if [[ "$LIMA_CLEANUP_NEEDED" != "1" ]]; then
    return "$rc"
  fi

  if is_truthy "$LIMA_KEEP_INSTANCE"; then
    echo "Keeping reusable Lima test instance: $LIMA_INSTANCE_NAME (LIMA_KEEP_INSTANCE=1)"
    LIMA_CLEANUP_NEEDED=0
    return "$rc"
  fi

  case "$LIMA_INSTANCE_NAME" in
    radiobox-test-*|radiobox-lima-test-*|radiobox-test-harness-lima)
      section "Cleaning up disposable Lima instance: $LIMA_INSTANCE_NAME"
      limactl stop "$LIMA_INSTANCE_NAME" >/dev/null 2>&1 || true
      limactl delete -f "$LIMA_INSTANCE_NAME" >/dev/null 2>&1 || true
      LIMA_CLEANUP_NEEDED=0
      ;;
    *)
      echo "ERROR: refusing to clean up non-test Lima instance '$LIMA_INSTANCE_NAME'" >&2
      return 1
      ;;
  esac

  return "$rc"
}

on_exit() {
  local rc=$?
  cleanup_lima
  exit "$rc"
}

trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

run_local() {
  section "Local isolated and mocked tests"
  (
    cd "$REPO_ROOT"
    cargo test
  )
  (
    cd "$REPO_ROOT/resolver"
    npm run build
    npm test
  )
  (
    cd "$REPO_ROOT"
    python3 -m unittest discover -s deploy/_lib/tests -t .
  )
  ok "local isolated and mocked tests passed"
}

run_lima() {
  local existing_status
  local playbook
  local ssh_host
  local ssh_port
  local -a extra_args=()

  validate_lima_instance_name
  require_command limactl
  require_command ansible-playbook
  require_command python3

  section "Disposable Lima live integration stage"
  LIMA_CLEANUP_NEEDED=1
  existing_status="$(lima_instance_status)"

  build_ansible_extra_vars_file
  while IFS= read -r arg; do
    [[ -n "$arg" ]] && extra_args+=("$arg")
  done < <(ansible_extra_args)

  clear_requested_image_archives

  (
    cd "$REPO_ROOT"
    INSTANCE_NAME="$LIMA_INSTANCE_NAME" \
      VM_INSTANCE_NAME="$LIMA_INSTANCE_NAME" \
      VM_TYPE="$LIMA_VM_TYPE" \
      VM_MEMORY_GIB="$LIMA_VM_MEMORY_GIB" \
      VM_USER="$LIMA_VM_USER" \
      python3 deploy/vm/bootstrap_lima_vm.py
  )

  ssh_host=""
  ssh_port=""
  while IFS= read -r endpoint_part; do
    if [[ -z "$ssh_host" ]]; then
      ssh_host="$endpoint_part"
    elif [[ -z "$ssh_port" ]]; then
      ssh_port="$endpoint_part"
      break
    fi
  done < <(resolve_lima_ssh_endpoint)
  [[ -n "$ssh_host" && -n "$ssh_port" ]] || die "Could not resolve Lima SSH endpoint for $LIMA_INSTANCE_NAME"

  export RADIOBOX_LIMA_INSTANCE_NAME="$LIMA_INSTANCE_NAME"
  export RADIOBOX_LIMA_SSH_HOST="$ssh_host"
  export RADIOBOX_LIMA_SSH_PORT="$ssh_port"
  export RADIOBOX_LIMA_SSH_USER="$LIMA_VM_USER"

  if is_truthy "$LIMA_KEEP_INSTANCE" && [[ -n "$existing_status" ]]; then
    playbook="update.yml"
  else
    playbook="bootstrap.yml"
  fi

  section "Applying canonical Ansible deployment to Lima"
  run_ansible_playbook "$playbook" --limit radiobox-lima "${extra_args[@]}"

  section "Verifying canonical Ansible deployment on Lima"
  run_ansible_playbook verify.yml --limit radiobox-lima

  section "Resolver live integration tests against Lima"
  start_lima_resolver_tunnel
  (
    cd "$REPO_ROOT/resolver"
    RESOLVER_URL="${LIMA_RESOLVER_URL:-http://127.0.0.1:$LIMA_RESOLVER_HOST_PORT}" \
      RADIOBOX_LIVE_INTEGRATION=1 \
      RADIOBOX_SKIP_BBC_BROWSER_TESTS=1 \
      npm run test:integration:live
  )

  ok "Lima live integration stage passed"
}

run_utm() {
  local utm_host
  local utm_port
  local utm_user
  local utm_provider

  if is_truthy "$SKIP_UTM_E2E"; then
    echo "PARTIAL RUN: skipping UTM full audio/wake-word e2e because SKIP_UTM_E2E=1."
    echo "PARTIAL RUN: local and Lima stages do not validate full audio or wake-word end-to-end behaviour."
    return 0
  fi

  utm_provider="${UTM_VM_PROVIDER:-ssh}"
  utm_host="${UTM_VM_HOST:-${VM_HOST:-}}"
  utm_port="${UTM_VM_PORT:-${VM_PORT:-22}}"
  utm_user="${UTM_VM_USER:-${VM_USER:-}}"

  [[ -n "$utm_host" ]] || die "UTM stage requires UTM_VM_HOST or VM_HOST to point at the developer-managed SSH target."
  [[ -n "$utm_user" ]] || die "UTM stage requires UTM_VM_USER or VM_USER to identify the guest login user."

  section "Developer-managed UTM full e2e stage"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/verify.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-stop-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-live-radio-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh"
  ok "UTM full audio/wake-word e2e stage passed"
}

case "$MODE" in
  all)
    run_local
    run_lima
    run_utm
    ;;
  local)
    run_local
    ;;
  lima)
    run_lima
    ;;
  utm)
    run_utm
    ;;
  *)
    die "Usage: $0 [all|local|lima|utm]"
    ;;
esac
