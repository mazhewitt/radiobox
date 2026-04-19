#!/usr/bin/env bash
# deploy.sh — build locally, rsync to VM, restart service
# Run from the repo root or vm-service/ directory.
# Requires: VM_HOST, VM_USER, VM_DEPLOY_PATH in vm-service/.env

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
VM_SERVICE_DIR="$REPO_ROOT/vm-service"

# Load .env for VM connection vars (BBC_ID vars stay on the VM only)
ENV_FILE="$VM_SERVICE_DIR/.env"
if [[ ! -f "$ENV_FILE" ]]; then
  echo "Error: $ENV_FILE not found. Copy .env.example and fill in values." >&2
  exit 1
fi

# Parse only deploy connection vars from .env (portable, no process substitution)
VM_HOST=""
VM_USER=""
VM_DEPLOY_PATH=""
while IFS='=' read -r key value; do
  case "$key" in
    VM_HOST) VM_HOST="$value" ;;
    VM_USER) VM_USER="$value" ;;
    VM_DEPLOY_PATH) VM_DEPLOY_PATH="$value" ;;
  esac
done < "$ENV_FILE"

: "${VM_HOST:?VM_HOST not set in .env}"
: "${VM_USER:?VM_USER not set in .env}"
: "${VM_DEPLOY_PATH:?VM_DEPLOY_PATH not set in .env}"

REMOTE="${VM_USER}@${VM_HOST}"

echo "→ Checking VM runtime prerequisite..."
if ! ssh "$REMOTE" 'test -x /usr/bin/chromium'; then
  echo "Error: /usr/bin/chromium not found or not executable on ${REMOTE}." >&2
  echo "       Run deploy/vm/setup.sh on the VM first." >&2
  exit 1
fi

echo "→ Building TypeScript..."
cd "$VM_SERVICE_DIR"
npm run build

echo "→ Syncing to ${REMOTE}:${VM_DEPLOY_PATH}..."
if ssh "$REMOTE" "command -v rsync >/dev/null 2>&1"; then
  rsync -az --delete --exclude='.env' --exclude='vm-service.log' --exclude='bbc-storage-state.json' --exclude='node_modules' \
    dist/ \
    package.json \
    package-lock.json \
    "$REMOTE:$VM_DEPLOY_PATH/"
else
  echo "→ rsync not found on VM — falling back to scp..."
  ssh "$REMOTE" "mkdir -p $VM_DEPLOY_PATH"
  scp -rq dist/* package.json package-lock.json "$REMOTE:$VM_DEPLOY_PATH/"
fi

# Conditionally install dependencies only when package-lock.json changed
LOCAL_HASH=$(md5 -q package-lock.json 2>/dev/null || md5sum package-lock.json | cut -d' ' -f1)
REMOTE_HASH=$(ssh "$REMOTE" "md5sum $VM_DEPLOY_PATH/package-lock.json 2>/dev/null | cut -d' ' -f1" || echo "")
REMOTE_HAS_NODE_MODULES=$(ssh "$REMOTE" "[[ -d $VM_DEPLOY_PATH/node_modules ]] && echo yes || echo no")

if [[ "$LOCAL_HASH" != "$REMOTE_HASH" || "$REMOTE_HAS_NODE_MODULES" != "yes" ]]; then
  echo "→ Dependencies changed — running npm install on VM..."
  ssh "$REMOTE" "cd $VM_DEPLOY_PATH && npm install --production --ignore-scripts"
else
  echo "→ Dependencies unchanged — skipping npm install."
fi

echo "→ Ensuring NordVPN CLI is available on VM..."
if ! ssh "$REMOTE" "command -v nordvpn >/dev/null 2>&1"; then
  echo "Error: nordvpn CLI not found on ${REMOTE}. Run deploy/vm/setup.sh on the VM first." >&2
  exit 1
fi

echo "→ Verifying LAN discovery is enabled..."
ssh "$REMOTE" "nordvpn set lan-discovery enable >/dev/null 2>&1; nordvpn settings | grep -qi 'LAN Discovery: enabled'"

echo "→ Ensuring VPN is connected..."
ssh "$REMOTE" "nordvpn status | grep -q 'Connected' || nordvpn connect uk"

echo "→ Restarting service..."
ssh "$REMOTE" "sudo systemctl restart vm-service"

echo "✓ Deployed to ${REMOTE}:${VM_DEPLOY_PATH}"
