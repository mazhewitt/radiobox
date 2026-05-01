#!/usr/bin/env bash

# Required env vars:
#   VM_SSH   — SSH target for the guest, e.g. user@192.168.64.4
#              (or set in resolver/.env as VM_USER and VM_HOST)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env}"

source "$REPO_ROOT/deploy/lib/remote.sh"

ok() {
  echo "✓ $*"
}

# Resolve VM_SSH from env or .env file
if [[ -z "${VM_SSH:-}" ]]; then
  VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
  VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
  if [[ -n "$VM_HOST" && -n "$VM_USER" ]]; then
    VM_SSH="${VM_USER}@${VM_HOST}"
  else
    die "VM_SSH is not set and VM_HOST/VM_USER are not in $ENV_FILE. Set VM_SSH=user@<vm-ip> before running."
  fi
fi

log "step 1/3: build and push orchestrator image"
bash "$REPO_ROOT/deploy/satellite/build-and-push-orchestrator.sh"
ok "image built and pushed"

log "step 2/3: restarting radiobox-orchestrator.service on $VM_SSH"
ssh "$VM_SSH" sudo systemctl restart radiobox-orchestrator.service
ok "service restarted"

log "step 3/3: polling /health on port 8080"
VM_HOST_FOR_POLL="${VM_SSH##*@}"

deadline=$((SECONDS + 30))
while true; do
  if curl -sf --max-time 5 "http://${VM_HOST_FOR_POLL}:8080/health" >/dev/null 2>&1; then
    ok "orchestrator /health is reachable at http://${VM_HOST_FOR_POLL}:8080/health"
    break
  fi

  if (( SECONDS >= deadline )); then
    echo "FAIL: orchestrator did not respond on /health within 30 seconds" >&2
    echo "Check: ssh $VM_SSH 'journalctl -u radiobox-orchestrator.service -n 50 --no-pager; podman logs radiobox-orchestrator'" >&2
    exit 1
  fi

  sleep 2
done

log "push complete — orchestrator is live on $VM_SSH"
