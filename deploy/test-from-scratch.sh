#!/usr/bin/env bash
# Validate the full bootstrap path against a disposable, fresh Lima instance.
# Creates radiobox-test-from-scratch-lima, applies bootstrap.yml, runs verify.yml,
# and tears down the instance on completion (success or failure).
#
# This target is NOT part of make test-all. Run it explicitly when changing
# deploy/ansible/**, deploy/vm/bootstrap_lima_vm.py, or Quadlet unit files.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

INSTANCE_NAME="radiobox-test-from-scratch-lima"
LIMA_VM_USER="${LIMA_VM_USER:-${USER}}"
LIMA_VM_TYPE="${LIMA_VM_TYPE:-vz}"
RADIOBOX_TEST_OLLAMA_URL="${RADIOBOX_TEST_OLLAMA_URL:-http://host.lima.internal:11434}"
RADIOBOX_TEST_EXTRA_VARS_FILE="${RADIOBOX_TEST_EXTRA_VARS_FILE:-}"

CLEANUP_NEEDED=0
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

require_command() {
  command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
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
  # env_rendering asserts wake_chime_device per host. The disposable Lima has
  # no real audio hardware (same situation as UTM), so the UTM default is the
  # right value here. Without this the bootstrap fails the §6.4 assert before
  # image_delivery even runs.
  append_yaml_var "$file" "wake_chime_device" "default"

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

run_ansible_playbook() {
  local playbook="$1"
  shift
  local -a args=("$@")

  (
    cd "$REPO_ROOT/deploy/ansible"
    ANSIBLE_CONFIG=ansible.cfg ansible-playbook "$playbook" "${args[@]}"
  )
}

resolve_lima_ssh_endpoint() {
  python3 - <<'PY' "$REPO_ROOT" "$INSTANCE_NAME"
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

cleanup_instance() {
  local rc=$?

  [[ -n "$TEMP_EXTRA_VARS_FILE" ]] && rm -f "$TEMP_EXTRA_VARS_FILE" && TEMP_EXTRA_VARS_FILE=""

  if [[ "$CLEANUP_NEEDED" != "1" ]]; then
    return "$rc"
  fi

  section "Cleaning up disposable Lima instance: $INSTANCE_NAME"
  limactl stop "$INSTANCE_NAME" >/dev/null 2>&1 || true
  limactl delete -f "$INSTANCE_NAME" >/dev/null 2>&1 || true
  CLEANUP_NEEDED=0
  return "$rc"
}

trap cleanup_instance EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

require_command limactl
require_command ansible-playbook
require_command python3

section "From-scratch deployment validation"
log "Instance: $INSTANCE_NAME (null audio, disposable)"

CLEANUP_NEEDED=1

build_ansible_extra_vars_file
extra_args=()
[[ -n "$RADIOBOX_TEST_EXTRA_VARS_FILE" ]] && extra_args+=("-e" "@$RADIOBOX_TEST_EXTRA_VARS_FILE")
[[ -n "$TEMP_EXTRA_VARS_FILE" ]] && extra_args+=("-e" "@$TEMP_EXTRA_VARS_FILE")

(
  cd "$REPO_ROOT"
  INSTANCE_NAME="$INSTANCE_NAME" \
    VM_INSTANCE_NAME="$INSTANCE_NAME" \
    VM_TYPE="$LIMA_VM_TYPE" \
    VM_USER="$LIMA_VM_USER" \
    LIMA_AUDIO_DEVICE='' \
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
[[ -n "$ssh_host" && -n "$ssh_port" ]] || die "Could not resolve Lima SSH endpoint for $INSTANCE_NAME"

export RADIOBOX_LIMA_SSH_HOST="$ssh_host"
export RADIOBOX_LIMA_SSH_PORT="$ssh_port"
export RADIOBOX_LIMA_SSH_USER="$LIMA_VM_USER"

section "Applying Ansible bootstrap to fresh Lima instance"
run_ansible_playbook bootstrap.yml --limit radiobox-lima "${extra_args[@]}"

section "Verifying Quadlet stack on freshly bootstrapped instance"
run_ansible_playbook verify.yml --limit radiobox-lima

ok "From-scratch deployment validation passed"
