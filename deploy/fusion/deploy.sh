#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ANSIBLE_DIR="$REPO_ROOT/deploy/ansible"

usage() {
  cat <<'USAGE'
Usage:
  deploy/fusion/deploy.sh [deploy|bootstrap|update|health|verify] [host]
  deploy/fusion/deploy.sh [host]

Environment:
  VM_HOST                VM guest SSH host, if host arg is omitted
  VM_USER                VM guest SSH user (default: $USER)
  VM_PORT                VM guest SSH port (default: 22)
  VM_ANSIBLE_LIMIT       Inventory host/limit to use (default: radiobox-vm)
  VM_OLLAMA_BASE_URL     Override the Ollama URL (default: unset → use inventory host_vars)
  DEPLOY_VM_SKIP_HEALTH  Set to 1 to skip the fast health check after bootstrap/update/deploy
  DEPLOY_VM_RUN_VERIFY   Set to 1 to run slow verify.yml after the fast health check
USAGE
}

is_mode() {
  case "${1:-}" in
    deploy|bootstrap|update|health|verify)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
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

die() {
  echo "Error: $*" >&2
  exit 1
}

mode="deploy"
host="${VM_HOST:-}"

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  usage
  exit 0
fi

if is_mode "${1:-}"; then
  mode="$1"
  shift
fi

if [[ -n "${1:-}" ]]; then
  host="$1"
  shift
fi

[[ $# -eq 0 ]] || die "unexpected argument(s): $*"
[[ -n "$host" ]] || die "VM host is required. Pass it as an argument or set VM_HOST."

port="${VM_PORT:-22}"
user="${VM_USER:-${USER:-}}"
limit="${VM_ANSIBLE_LIMIT:-radiobox-vm}"
# Optional escape hatch only. By default the Ollama endpoint comes from
# inventory (host_vars/radiobox-vm.yml → laptop mDNS name), which is the single
# source of truth. Setting VM_OLLAMA_BASE_URL/OLLAMA_BASE_URL passes an
# -e override (highest Ansible precedence) — leave it unset to use inventory.
ollama_base_url="${VM_OLLAMA_BASE_URL:-${OLLAMA_BASE_URL:-}}"

[[ -n "$user" ]] || die "VM SSH user is required. Set VM_USER."

export ANSIBLE_CONFIG="${ANSIBLE_CONFIG:-$ANSIBLE_DIR/ansible.cfg}"
export ANSIBLE_LOCAL_TEMP="${ANSIBLE_LOCAL_TEMP:-/private/tmp/radiobox-ansible-local}"
# Remote temp stays at Ansible's default ~/.ansible/tmp (never the guest /tmp,
# which has flipped to 0755 root: .scratch/dev-vm-tmp-perms-regress-on-boot/01).
# An exported ANSIBLE_REMOTE_TEMP still overrides it.
export ANSIBLE_SSH_CONTROL_PATH_DIR="${ANSIBLE_SSH_CONTROL_PATH_DIR:-/private/tmp/radiobox-ansible-cp}"
mkdir -p "$ANSIBLE_LOCAL_TEMP" "$ANSIBLE_SSH_CONTROL_PATH_DIR"

export VM_HOST="$host"
export VM_PORT="$port"
export VM_USER="$user"

run_playbook() {
  local playbook="$1"
  shift

  (
    cd "$ANSIBLE_DIR"
    if [[ -n "$ollama_base_url" ]]; then
      ansible-playbook "$playbook" --limit "$limit" -e "ollama_base_url=$ollama_base_url" "$@"
    else
      ansible-playbook "$playbook" --limit "$limit" "$@"
    fi
  )
}

run_health_check() {
  (
    cd "$REPO_ROOT"
    VM_PROVIDER=ssh \
      VM_HOST="$host" \
      VM_PORT="$port" \
      VM_USER="$user" \
      bash deploy/satellite/health-check.sh
  )
}

post_deploy_checks() {
  if ! is_truthy "${DEPLOY_VM_SKIP_HEALTH:-0}"; then
    run_health_check
  fi

  if is_truthy "${DEPLOY_VM_RUN_VERIFY:-0}"; then
    # a post-deploy run is exactly what should prove recovery
    run_playbook verify.yml -e verify_invasive=true
  fi
}

remote_has_radiobox_stack() {
  ssh \
    -o BatchMode=yes \
    -o StrictHostKeyChecking=no \
    -o UserKnownHostsFile=/dev/null \
    -p "$port" \
    "${user}@${host}" \
    "sudo test -f /etc/containers/systemd/radiobox-resolver.container && sudo test -f /etc/containers/systemd/radiobox-gluetun.container && sudo test -f /etc/radiobox/resolver.env" \
    >/dev/null 2>&1
}

# VM-only preflight: reset a guest /tmp that is not 1777, loud + logged
# (.scratch/dev-vm-tmp-perms-regress-on-boot/01 unit 2). A no-op for any
# limit that is not a dev VM host (never the Pi). Its guest transport skips
# known_hosts like remote_has_radiobox_stack and Ansible (host_key_checking =
# False), so a rebuilt VM or an unknown VM_HOST IP never gates the deploy here.
selfheal_run_root() {
  _selfheal_bounded "$SELFHEAL_SSH_TIMEOUT_S" \
    ssh -o ConnectTimeout=10 -o BatchMode=yes -o ServerAliveInterval=5 -o ServerAliveCountMax=3 \
    -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR \
    -p "$port" "${user}@${host}" "sudo bash -lc $(printf '%q' "$1")"
}
# shellcheck source=../lib/remote.sh
source "$REPO_ROOT/deploy/lib/remote.sh"
# shellcheck source=../lib/vm_selfheal.sh
source "$REPO_ROOT/deploy/lib/vm_selfheal.sh"
if ! VM_PROVIDER=ssh heal_vm_tmp_mode "$limit"; then
  die "VM preflight: guest /tmp is not 1777 and the self-heal did not fix it"
fi

echo "Deploying Radiobox to Fusion VM target ${user}@${host}:${port} via Ansible limit ${limit}"
echo "Using VM Ollama endpoint ${ollama_base_url:-<inventory host_vars>}"

case "$mode" in
  deploy)
    selected_playbook="bootstrap.yml"
    if remote_has_radiobox_stack; then
      selected_playbook="update.yml"
    fi
    run_playbook "$selected_playbook"
    post_deploy_checks
    ;;
  bootstrap)
    run_playbook bootstrap.yml
    post_deploy_checks
    ;;
  update)
    run_playbook update.yml
    post_deploy_checks
    ;;
  health)
    run_health_check
    ;;
  verify)
    run_playbook verify.yml -e verify_invasive=true
    ;;
esac
