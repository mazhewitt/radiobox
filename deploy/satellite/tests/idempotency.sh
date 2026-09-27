#!/usr/bin/env bash

set -euo pipefail

_E2E_DEFER_TARGET_LOAD=1
LOG_DIR="$(mktemp -d)"
FIRST_LOG="$LOG_DIR/update-first.log"
SECOND_LOG="$LOG_DIR/update-second.log"

source "$(dirname "${BASH_SOURCE[0]}")/_e2e_lib.sh"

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