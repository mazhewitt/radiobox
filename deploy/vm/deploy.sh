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
# shellcheck disable=SC1090
source <(grep -E '^(VM_HOST|VM_USER|VM_DEPLOY_PATH)=' "$ENV_FILE")

: "${VM_HOST:?VM_HOST not set in .env}"
: "${VM_USER:?VM_USER not set in .env}"
: "${VM_DEPLOY_PATH:?VM_DEPLOY_PATH not set in .env}"

REMOTE="${VM_USER}@${VM_HOST}"

echo "→ Building TypeScript..."
cd "$VM_SERVICE_DIR"
npm run build

echo "→ Syncing to ${REMOTE}:${VM_DEPLOY_PATH}..."
rsync -az --delete \
  dist/ \
  package.json \
  package-lock.json \
  "$REMOTE:$VM_DEPLOY_PATH/"

# Conditionally install dependencies only when package-lock.json changed
LOCAL_HASH=$(md5 -q package-lock.json 2>/dev/null || md5sum package-lock.json | cut -d' ' -f1)
REMOTE_HASH=$(ssh "$REMOTE" "md5sum $VM_DEPLOY_PATH/package-lock.json 2>/dev/null | cut -d' ' -f1" || echo "")

if [[ "$LOCAL_HASH" != "$REMOTE_HASH" ]]; then
  echo "→ Dependencies changed — running npm install on VM..."
  ssh "$REMOTE" "cd $VM_DEPLOY_PATH && npm install --production --ignore-scripts"
else
  echo "→ Dependencies unchanged — skipping npm install."
fi

echo "→ Restarting service..."
ssh "$REMOTE" "sudo systemctl restart vm-service || (cd $VM_DEPLOY_PATH && pkill -f 'node.*index.js' || true && nohup node index.js > vm-service.log 2>&1 &)"

echo "✓ Deployed to ${REMOTE}:${VM_DEPLOY_PATH}"
