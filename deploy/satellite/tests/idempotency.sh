#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
LOG_DIR="$(mktemp -d)"
FIRST_LOG="$LOG_DIR/update-first.log"
SECOND_LOG="$LOG_DIR/update-second.log"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"

if ! vm_target_is_configured; then
  echo "skip: no deployment target configured — set VM_INSTANCE_NAME for Lima or VM_HOST/VM_USER for SSH" >&2
  exit 0
fi

PLAYBOOK_LIMIT="${RADIOBOX_DEPLOY_LIMIT:-laptop_vms}"

run_update() {
  (
    cd "$REPO_ROOT/deploy/ansible"
    ANSIBLE_CONFIG=ansible.cfg ansible-playbook update.yml --limit "$PLAYBOOK_LIMIT"
  )
}

echo "→ Running first update pass..."
run_update | tee "$FIRST_LOG"

echo "→ Running second update pass..."
run_update | tee "$SECOND_LOG"

if grep -Eq 'changed=[1-9]' "$SECOND_LOG"; then
  echo "Error: second update pass still reported changed tasks. See $SECOND_LOG" >&2
  exit 1
fi

if ! grep -q 'changed=0' "$SECOND_LOG"; then
  echo "Error: second update pass did not reach a changed=0 recap. See $SECOND_LOG" >&2
  exit 1
fi

echo "✓ Idempotency check passed. Logs saved under $LOG_DIR"