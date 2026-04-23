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

if [[ ! -f "$ENV_FILE" ]]; then
  echo "Error: $ENV_FILE not found. Copy .env.example and fill in values." >&2
  exit 1
fi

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

VM_PROVIDER="$(read_env_value "$ENV_FILE" VM_PROVIDER || true)"
VM_INSTANCE_NAME="$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)"
VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
VM_DEPLOY_PATH="$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)"
NORDVPN_CONNECT_GROUP="$(read_env_value "$ENV_FILE" NORDVPN_CONNECT_GROUP || true)"

if [[ -z "$VM_PROVIDER" ]]; then
  if [[ -n "$VM_INSTANCE_NAME" ]]; then
    VM_PROVIDER="multipass"
  else
    VM_PROVIDER="ssh"
  fi
fi

if [[ -z "$NORDVPN_CONNECT_GROUP" ]]; then
  NORDVPN_CONNECT_GROUP="uk"
fi

case "$VM_PROVIDER" in
  multipass)
    : "${VM_INSTANCE_NAME:?VM_INSTANCE_NAME not set in .env}"
    : "${VM_USER:=ubuntu}"
    require_command multipass
    ;;
  ssh)
    : "${VM_HOST:?VM_HOST not set in .env}"
    : "${VM_USER:?VM_USER not set in .env}"
    ;;
  *)
    die "VM_PROVIDER must be either 'multipass' or 'ssh' (got '$VM_PROVIDER')"
    ;;
esac

: "${VM_DEPLOY_PATH:?VM_DEPLOY_PATH not set in .env}"

REMOTE=""
if [[ "$VM_PROVIDER" == "ssh" ]]; then
  REMOTE="${VM_USER}@${VM_HOST}"
fi

run_remote() {
  local script="$1"
  local guest_home="/home/$VM_USER"

  if [[ "$VM_PROVIDER" == "multipass" ]]; then
    multipass exec "$VM_INSTANCE_NAME" -- sudo -H -u "$VM_USER" env HOME="$guest_home" bash -lc "$script"
  else
    ssh "$REMOTE" bash -lc "$script"
  fi
}

run_remote_root() {
  local script="$1"

  if [[ "$VM_PROVIDER" == "multipass" ]]; then
    multipass exec "$VM_INSTANCE_NAME" -- sudo bash -lc "$script"
  else
    ssh "$REMOTE" bash -lc "$script"
  fi
}

run_remote_with_guest_env() {
  local script="$1"
  run_remote "set -a; if [[ -f '$VM_DEPLOY_PATH/.env' ]]; then source '$VM_DEPLOY_PATH/.env'; fi; set +a; $script"
}

copy_guest_env_file() {
  local source_file="$1"

  if [[ "$VM_PROVIDER" == "multipass" ]]; then
    multipass transfer "$source_file" "$VM_INSTANCE_NAME:/tmp/radiobox-vm-service.env"
    run_remote_root "install -d -m 755 -o '$VM_USER' -g '$VM_USER' '$VM_DEPLOY_PATH' && install -m 600 -o '$VM_USER' -g '$VM_USER' /tmp/radiobox-vm-service.env '$VM_DEPLOY_PATH/.env' && rm -f /tmp/radiobox-vm-service.env"
  else
    scp "$source_file" "$REMOTE:/tmp/radiobox-vm-service.env"
    run_remote "mkdir -p '$VM_DEPLOY_PATH' && cp /tmp/radiobox-vm-service.env '$VM_DEPLOY_PATH/.env' && rm -f /tmp/radiobox-vm-service.env"
  fi
}

build_guest_env_file() {
  local tmp
  local key
  local value

  tmp="$(mktemp)"

  for key in BBC_ID_EMAIL BBC_ID_PASSWORD STORAGE_STATE_PATH CHROMIUM_BINARY PORT HOST CDP_PORT NORDVPN_ACCESS_TOKEN NORDVPN_CONNECT_GROUP; do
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

check_vm_runtime() {
  log "Checking VM runtime prerequisite..."
  run_remote 'test -x /usr/bin/chromium || test -x /snap/bin/chromium || test -x /usr/bin/chromium-browser' || {
    die "no supported Chromium binary found on the guest. Expected /usr/bin/chromium (Debian) or /snap/bin/chromium (Ubuntu 24.04 Multipass). Run deploy/vm/setup.sh on the VM first."
  }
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
    if ssh "$REMOTE" 'command -v rsync >/dev/null 2>&1'; then
      rsync -az --delete --exclude='.env' --exclude='vm-service.log' --exclude='bbc-storage-state.json' --exclude='node_modules' \
        "$VM_SERVICE_DIR/dist/" \
        "$VM_SERVICE_DIR/package.json" \
        "$VM_SERVICE_DIR/package-lock.json" \
        "$REMOTE:$VM_DEPLOY_PATH/"
    else
      log "rsync not found on guest — falling back to scp..."
      run_remote "mkdir -p '$VM_DEPLOY_PATH'"
      scp -rq "$VM_SERVICE_DIR/dist"/* "$VM_SERVICE_DIR/package.json" "$VM_SERVICE_DIR/package-lock.json" "$REMOTE:$VM_DEPLOY_PATH/"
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

ensure_nordvpn_ready() {
  local script

  read -r -d '' script <<'EOF' || true
command -v nordvpn >/dev/null 2>&1 || {
  echo "nordvpn CLI not found on guest. Run deploy/vm/setup.sh on the VM first." >&2
  exit 1
}

nordvpn set lan-discovery enable >/dev/null 2>&1 || true

if nordvpn status 2>&1 | grep -q 'Connected'; then
  exit 0
fi

if nordvpn connect "${NORDVPN_CONNECT_GROUP:-uk}" >/tmp/radiobox-nordvpn-connect.log 2>&1; then
  exit 0
fi

if grep -Eqi 'login|logged in|authenticate|token' /tmp/radiobox-nordvpn-connect.log; then
  if [[ -z "${NORDVPN_ACCESS_TOKEN:-}" ]]; then
    echo "NordVPN login required. Add NORDVPN_ACCESS_TOKEN to vm-service/.env before rerunning deploy." >&2
    cat /tmp/radiobox-nordvpn-connect.log >&2
    exit 1
  fi

  nordvpn login --token "${NORDVPN_ACCESS_TOKEN}" >/tmp/radiobox-nordvpn-login.log 2>&1 || {
    cat /tmp/radiobox-nordvpn-login.log >&2
    exit 1
  }

  nordvpn connect "${NORDVPN_CONNECT_GROUP:-uk}" >/tmp/radiobox-nordvpn-connect.log 2>&1 || {
    cat /tmp/radiobox-nordvpn-connect.log >&2
    exit 1
  }

  exit 0
fi

cat /tmp/radiobox-nordvpn-connect.log >&2
exit 1
EOF

  log "Ensuring NordVPN is ready on the guest..."
  run_remote_with_guest_env "$script"
}

restart_service() {
  log "Restarting vm-service..."
  run_remote "sudo systemctl restart vm-service"
}

log "Deploy provider: $VM_PROVIDER"
if [[ "$VM_PROVIDER" == "multipass" ]]; then
  log "Multipass instance: $VM_INSTANCE_NAME"
else
  log "SSH target: $REMOTE"
fi

log "Syncing guest environment..."
guest_env_file="$(build_guest_env_file)"
trap 'rm -f "$guest_env_file"' EXIT
copy_guest_env_file "$guest_env_file"

check_vm_runtime

log "Building TypeScript..."
(
  cd "$VM_SERVICE_DIR"
  npm run build
)

sync_payload
install_dependencies_if_needed
ensure_nordvpn_ready
restart_service

if [[ "$VM_PROVIDER" == "multipass" ]]; then
  log "Deployed to Multipass instance '$VM_INSTANCE_NAME:$VM_DEPLOY_PATH'"
else
  log "Deployed to ${REMOTE}:${VM_DEPLOY_PATH}"
fi
