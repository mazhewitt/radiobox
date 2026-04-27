#!/usr/bin/env bash
# deploy.sh — build locally, sync vm-service to the guest, and restart the service.
# Supports either:
#   - direct guest transport via Multipass (`VM_PROVIDER=multipass`), or
#   - legacy SSH/rsync transport (`VM_PROVIDER=ssh`).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
VM_SERVICE_DIR="$REPO_ROOT/vm-service"
ENV_FILE="$VM_SERVICE_DIR/.env"

source "$SCRIPT_DIR/../lib/remote.sh"

if [[ ! -f "$ENV_FILE" ]]; then
  echo "Error: $ENV_FILE not found. Copy .env.example and fill in values." >&2
  exit 1
fi

VM_PROVIDER="$(read_env_value "$ENV_FILE" VM_PROVIDER || true)"
VM_INSTANCE_NAME="$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)"
VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
VM_DEPLOY_PATH="$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)"
NORDVPN_CONNECT_GROUP="$(read_env_value "$ENV_FILE" NORDVPN_CONNECT_GROUP || true)"

if [[ -z "$NORDVPN_CONNECT_GROUP" ]]; then
  NORDVPN_CONNECT_GROUP="uk"
fi

: "${VM_DEPLOY_PATH:?VM_DEPLOY_PATH not set in .env}"

resolve_vm_provider

build_guest_env_file() {
  local tmp
  local key
  local value

  tmp="$(mktemp)"

  for key in BBC_ID_EMAIL BBC_ID_PASSWORD STORAGE_STATE_PATH BROWSER_BINARY_PATH CDP_URL PORT HOST CDP_PORT NORDVPN_ACCESS_TOKEN NORDVPN_CONNECT_GROUP; do
    value="$(read_env_value "$ENV_FILE" "$key" || true)"
    append_env_if_set "$tmp" "$key" "$value"
  done

  if ! grep -q '^STORAGE_STATE_PATH=' "$tmp"; then
    echo 'STORAGE_STATE_PATH=bbc-storage-state.json' >> "$tmp"
  fi
  if ! grep -q '^PORT=' "$tmp"; then
    echo 'PORT=3000' >> "$tmp"
  fi
  if ! grep -q '^HOST=' "$tmp"; then
    echo 'HOST=0.0.0.0' >> "$tmp"
  fi
  if ! grep -q '^CDP_PORT=' "$tmp"; then
    echo 'CDP_PORT=9222' >> "$tmp"
  fi
  if ! grep -q '^NORDVPN_CONNECT_GROUP=' "$tmp"; then
    printf 'NORDVPN_CONNECT_GROUP=%s\n' "$NORDVPN_CONNECT_GROUP" >> "$tmp"
  fi

  printf '%s\n' "$tmp"
}

verify_network_isolation() {
  log "Checking BBC network isolation foundation..."

  if ! bash "$REPO_ROOT/deploy/satellite/verify.sh"; then
    die "BBC network isolation checks failed. Run deploy/satellite/setup.sh to provision the Gluetun-backed bbc netns before deploying vm-service."
  fi
}

sync_payload() {
  if [[ "$VM_PROVIDER" == "multipass" ]]; then
    log "Syncing payload via Multipass transfer..."
    run_remote_root "rm -rf /tmp/dist /tmp/package.json /tmp/package-lock.json && install -d -m 755 -o '$VM_USER' -g '$VM_USER' '$VM_DEPLOY_PATH'"
    multipass transfer -r "$VM_SERVICE_DIR/dist" "$VM_INSTANCE_NAME:/tmp/"
    multipass transfer "$VM_SERVICE_DIR/package.json" "$VM_INSTANCE_NAME:/tmp/package.json"
    multipass transfer "$VM_SERVICE_DIR/package-lock.json" "$VM_INSTANCE_NAME:/tmp/package-lock.json"
    run_remote_root "cp -R /tmp/dist/. '$VM_DEPLOY_PATH/' && cp /tmp/package.json /tmp/package-lock.json '$VM_DEPLOY_PATH/' && chown -R '$VM_USER:$VM_USER' '$VM_DEPLOY_PATH' && rm -rf /tmp/dist /tmp/package.json /tmp/package-lock.json"
  else
    log "Syncing payload via SSH..."
    if ssh "$(remote_target)" 'command -v rsync >/dev/null 2>&1'; then
      rsync -az --delete --exclude='.env' --exclude='vm-service.log' --exclude='bbc-storage-state.json' --exclude='node_modules' \
        "$VM_SERVICE_DIR/dist/" \
        "$VM_SERVICE_DIR/package.json" \
        "$VM_SERVICE_DIR/package-lock.json" \
        "$(remote_target):$VM_DEPLOY_PATH/"
    else
      log "rsync not found on guest — falling back to scp..."
      run_remote "mkdir -p '$VM_DEPLOY_PATH'"
      scp -rq "$VM_SERVICE_DIR/dist"/* "$VM_SERVICE_DIR/package.json" "$VM_SERVICE_DIR/package-lock.json" "$(remote_target):$VM_DEPLOY_PATH/"
    fi
  fi
}

install_dependencies_if_needed() {
  local local_hash
  local remote_hash
  local remote_has_node_modules

  local_hash="$(cd "$VM_SERVICE_DIR" && (md5 -q package-lock.json 2>/dev/null || md5sum package-lock.json | cut -d' ' -f1))"
  remote_hash="$(run_remote "md5sum '$VM_DEPLOY_PATH/package-lock.json' 2>/dev/null | cut -d' ' -f1" || true)"
  remote_has_node_modules="$(run_remote "[[ -d '$VM_DEPLOY_PATH/node_modules' ]] && echo yes || echo no")"

  if [[ "$local_hash" != "$remote_hash" || "$remote_has_node_modules" != "yes" ]]; then
    log "Dependencies changed — running npm install on the guest..."
    run_remote "cd '$VM_DEPLOY_PATH' && npm install --production --ignore-scripts"
  else
    log "Dependencies unchanged — skipping npm install."
  fi
}

refresh_vm_service_unit() {
  local script

  read -r -d '' script <<EOF || true
cat > /etc/systemd/system/vm-service.service <<'UNIT'
[Unit]
Description=Radiobox VM browser-control service
After=network.target radiobox-bbc-chromium.service
Wants=radiobox-bbc-chromium.service
StartLimitIntervalSec=300
StartLimitBurst=10

[Service]
Type=simple
KillMode=control-group
User=${VM_USER}
WorkingDirectory=${VM_DEPLOY_PATH}
ExecStartPre=+/bin/bash -lc 'ss -ltnp "( sport = :3000 )" | awk -F "pid=" '\''/pid=/{split(\$2,a,","); print a[1]}'\'' | xargs -r kill -9'
ExecStart=/usr/bin/node index.js
Restart=on-failure
RestartSec=5
EnvironmentFile=${VM_DEPLOY_PATH}/.env

[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable vm-service >/dev/null
EOF

  log "Refreshing vm-service systemd unit..."
  run_remote_root "$script"
}

prepare_browser_runtime() {
  log "Preparing Chromium CDP runtime..."

  run_remote_root "systemctl stop vm-service >/dev/null 2>&1 || true"
  run_remote_root "systemctl enable radiobox-bbc-chromium.service >/dev/null"
  run_remote_root "systemctl restart radiobox-bbc-chromium.service"
  run_remote_root "for _ in \$(seq 1 30); do curl -sf http://127.0.0.1:9222/json/version >/dev/null && exit 0; sleep 1; done; journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager >&2; exit 1"
}

restart_service() {
  log "Restarting vm-service..."
  run_remote "sudo systemctl restart vm-service"
}

log "Deploy provider: $VM_PROVIDER"
if [[ "$VM_PROVIDER" == "multipass" ]]; then
  log "Multipass instance: $VM_INSTANCE_NAME"
else
  log "SSH target: $(remote_target)"
fi

verify_network_isolation

log "Syncing guest environment..."
guest_env_file="$(build_guest_env_file)"
trap 'rm -f "$guest_env_file"' EXIT
copy_guest_env_file "$guest_env_file" "$VM_DEPLOY_PATH/.env" "$VM_USER"

log "Building TypeScript..."
(
  cd "$VM_SERVICE_DIR"
  npm run build
)

sync_payload
install_dependencies_if_needed
refresh_vm_service_unit
prepare_browser_runtime
restart_service

if [[ "$VM_PROVIDER" == "multipass" ]]; then
  log "Deployed to Multipass instance '$VM_INSTANCE_NAME:$VM_DEPLOY_PATH'"
else
  log "Deployed to $(remote_target):${VM_DEPLOY_PATH}"
fi
