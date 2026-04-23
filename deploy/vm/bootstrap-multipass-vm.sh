#!/usr/bin/env bash
# bootstrap-multipass-vm.sh — create or refresh the laptop-hosted Multipass VM
# and deploy vm-service into it.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
VM_SERVICE_DIR="$REPO_ROOT/vm-service"

INSTANCE_NAME="${INSTANCE_NAME:-radiobox-vm}"
VM_IMAGE="${VM_IMAGE:-24.04}"
VM_CPUS="${VM_CPUS:-2}"
VM_MEMORY="${VM_MEMORY:-4G}"
VM_DISK="${VM_DISK:-20G}"
BOOTSTRAP_USER="${BOOTSTRAP_USER:-ubuntu}"
LOCAL_USER="${LOCAL_USER:-$(whoami)}"
VM_USER="${VM_USER:-$LOCAL_USER}"
VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-/home/${VM_USER}/vm-service}"
LOCAL_SSH_PUBLIC_KEY_PATH="${LOCAL_SSH_PUBLIC_KEY_PATH:-}"
WRITE_LOCAL_ENV="${WRITE_LOCAL_ENV:-1}"
RUN_SMOKE_TEST="${RUN_SMOKE_TEST:-1}"
EXPECT_VPN_CONNECTED="${EXPECT_VPN_CONNECTED:-}"
DRY_RUN="${DRY_RUN:-0}"

log() {
  echo "→ $*"
}

warn() {
  echo "Warning: $*" >&2
}

die() {
  echo "Error: $*" >&2
  exit 1
}

require_command() {
  local cmd="$1"
  command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
}

run() {
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ '
    printf '%q ' "$@"
    printf '\n'
    return 0
  fi

  "$@"
}

host_run_in_vm_service_dir() {
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ (cd %q && %q' "$VM_SERVICE_DIR" "$1"
    shift
    for arg in "$@"; do
      printf ' %q' "$arg"
    done
    printf ')\n'
    return 0
  fi

  (
    cd "$VM_SERVICE_DIR"
    "$@"
  )
}

guest_exec() {
  run multipass exec "$INSTANCE_NAME" -- "$@"
}

guest_bash() {
  run multipass exec "$INSTANCE_NAME" -- bash -lc "$1"
}

local_ssh_public_key_path() {
  local candidate

  if [[ -n "$LOCAL_SSH_PUBLIC_KEY_PATH" ]]; then
    [[ -f "$LOCAL_SSH_PUBLIC_KEY_PATH" ]] || die "LOCAL_SSH_PUBLIC_KEY_PATH does not exist: $LOCAL_SSH_PUBLIC_KEY_PATH"
    printf '%s\n' "$LOCAL_SSH_PUBLIC_KEY_PATH"
    return 0
  fi

  for candidate in "$HOME/.ssh/id_ed25519.pub" "$HOME/.ssh/id_rsa.pub"; do
    if [[ -f "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done

  die "no local SSH public key found. Create ~/.ssh/id_ed25519.pub or set LOCAL_SSH_PUBLIC_KEY_PATH before rerunning bootstrap."
}

instance_exists() {
  multipass info "$INSTANCE_NAME" >/dev/null 2>&1
}

instance_state() {
  multipass info "$INSTANCE_NAME" | awk '/^State:/ { print $2; exit }'
}

instance_ip() {
  multipass info "$INSTANCE_NAME" | awk '/^IPv4:/ { print $2; exit }'
}

read_env_value() {
  local file="$1"
  local key="$2"

  [[ -f "$file" ]] || return 1
  awk -F= -v key="$key" '$1 == key { sub(/^[^=]*=/, "", $0); print $0; exit }' "$file"
}

upsert_env_value() {
  local file="$1"
  local key="$2"
  local value="$3"
  local tmp

  tmp="$(mktemp)"
  awk -v key="$key" -v value="$value" '
    BEGIN { done = 0 }
    $0 ~ "^" key "=" {
      print key "=" value
      done = 1
      next
    }
    { print }
    END {
      if (!done) {
        print key "=" value
      }
    }
  ' "$file" > "$tmp"
  mv "$tmp" "$file"
}

ensure_instance() {
  if instance_exists; then
    local state

    state="$(instance_state)"
    if [[ "$state" != "Running" ]]; then
      log "Starting existing Multipass instance: $INSTANCE_NAME"
      run multipass start "$INSTANCE_NAME"
    else
      log "Reusing existing Multipass instance: $INSTANCE_NAME"
    fi
  else
    log "Launching new Multipass instance: $INSTANCE_NAME"
    run multipass launch "$VM_IMAGE" \
      --name "$INSTANCE_NAME" \
      --cpus "$VM_CPUS" \
      --disk "$VM_DISK" \
      --memory "$VM_MEMORY" \
      --timeout 600
  fi
}

run_guest_setup() {
  local remote_setup="/tmp/radiobox-guest-setup.sh"
  local guest_home="/home/${VM_USER}"

  log "Copying guest provisioning script"
  run multipass transfer "$SCRIPT_DIR/setup.sh" "$INSTANCE_NAME:$remote_setup"

  log "Running guest provisioning script"
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ multipass exec %q -- bash -lc %q\n' "$INSTANCE_NAME" "sudo -H -u '$VM_USER' env HOME='$guest_home' bash '$remote_setup' '$VM_DEPLOY_PATH'"
    return 0
  fi

  if ! multipass exec "$INSTANCE_NAME" -- bash -lc "sudo -H -u '$VM_USER' env HOME='$guest_home' bash '$remote_setup' '$VM_DEPLOY_PATH'"; then
    die "guest provisioning failed. On Ubuntu 24.04 the usual blocker is NordVPN CLI install/auth. Install and authenticate NordVPN in '$INSTANCE_NAME', then rerun this script."
  fi
}

ensure_guest_login_user() {
  local ssh_key_path="$1"
  local remote_key="/tmp/radiobox-local-user-key.pub"

  log "Ensuring guest login user '$VM_USER' exists and has your SSH key"
  run multipass transfer "$ssh_key_path" "$INSTANCE_NAME:$remote_key"

  guest_bash "set -euo pipefail
if ! id -u '$VM_USER' >/dev/null 2>&1; then
  sudo useradd -m -s /bin/bash -G sudo '$VM_USER'
fi
sudo usermod -aG sudo '$VM_USER'
sudo install -d -m 700 -o '$VM_USER' -g '$VM_USER' '/home/$VM_USER/.ssh'
sudo touch '/home/$VM_USER/.ssh/authorized_keys'
pubkey=\"\$(cat '$remote_key')\"
if ! sudo grep -Fqx \"\$pubkey\" '/home/$VM_USER/.ssh/authorized_keys'; then
  printf '%s\\n' \"\$pubkey\" | sudo tee -a '/home/$VM_USER/.ssh/authorized_keys' >/dev/null
fi
sudo chown '$VM_USER:$VM_USER' '/home/$VM_USER/.ssh/authorized_keys'
sudo chmod 600 '/home/$VM_USER/.ssh/authorized_keys'
printf '%s\\n' '$VM_USER ALL=(ALL) NOPASSWD:ALL' | sudo tee '/etc/sudoers.d/90-radiobox-$VM_USER' >/dev/null
sudo chmod 440 '/etc/sudoers.d/90-radiobox-$VM_USER'
sudo systemctl enable ssh >/dev/null 2>&1 || true
sudo systemctl start ssh >/dev/null 2>&1 || true
rm -f '$remote_key'"
}

trust_guest_host_key() {
  local ip="$1"

  require_command ssh-keyscan
  require_command ssh-keygen

  log "Refreshing local known_hosts entry for $ip"
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ ssh-keygen -R %q >/dev/null 2>&1 || true\n' "$ip"
    printf '+ ssh-keyscan -H %q >> %q\n' "$ip" "$HOME/.ssh/known_hosts"
    return 0
  fi

  ssh-keygen -R "$ip" >/dev/null 2>&1 || true
  ssh-keyscan -H "$ip" >> "$HOME/.ssh/known_hosts"
}

verify_passwordless_ssh() {
  local ip="$1"

  log "Verifying passwordless SSH to $VM_USER@$ip"
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ ssh -o BatchMode=yes -o StrictHostKeyChecking=yes %q@%q true\n' "$VM_USER" "$ip"
    return 0
  fi

  ssh -o BatchMode=yes -o StrictHostKeyChecking=yes "$VM_USER@$ip" true >/dev/null 2>&1 || \
    die "passwordless SSH verification failed for $VM_USER@$ip. Ensure your local SSH key is usable without an interactive passphrase and rerun bootstrap."
}

detect_guest_chromium_binary() {
  if [[ "$DRY_RUN" == "1" ]]; then
    echo "/snap/chromium/current/usr/lib/chromium-browser/chrome"
    return 0
  fi

  multipass exec "$INSTANCE_NAME" -- bash -lc 'for candidate in /usr/bin/chromium /snap/chromium/current/usr/lib/chromium-browser/chrome /snap/bin/chromium /usr/bin/chromium-browser; do [[ -x "$candidate" ]] && { echo "$candidate"; exit 0; }; done; exit 1'
}

seed_guest_env() {
  local host_env="$VM_SERVICE_DIR/.env"
  local guest_env_tmp
  local chromium_binary="$1"
  local key
  local value

  guest_env_tmp="$(mktemp)"

  for key in BBC_ID_EMAIL BBC_ID_PASSWORD STORAGE_STATE_PATH PORT HOST CDP_PORT; do
    value="$(read_env_value "$host_env" "$key" || true)"
    if [[ -n "$value" ]]; then
      printf '%s=%s\n' "$key" "$value" >> "$guest_env_tmp"
    fi
  done

  if ! grep -q '^STORAGE_STATE_PATH=' "$guest_env_tmp"; then
    echo 'STORAGE_STATE_PATH=bbc-storage-state.json' >> "$guest_env_tmp"
  fi
  if ! grep -q '^PORT=' "$guest_env_tmp"; then
    echo 'PORT=3000' >> "$guest_env_tmp"
  fi
  if ! grep -q '^HOST=' "$guest_env_tmp"; then
    echo 'HOST=0.0.0.0' >> "$guest_env_tmp"
  fi
  if ! grep -q '^CDP_PORT=' "$guest_env_tmp"; then
    echo 'CDP_PORT=9222' >> "$guest_env_tmp"
  fi
  echo "CHROMIUM_BINARY=$chromium_binary" >> "$guest_env_tmp"

  log "Seeding guest vm-service .env"
  run multipass transfer "$guest_env_tmp" "$INSTANCE_NAME:/tmp/radiobox-vm-service.env"
  guest_bash "mkdir -p '$VM_DEPLOY_PATH' && cp /tmp/radiobox-vm-service.env '$VM_DEPLOY_PATH/.env'"
  rm -f "$guest_env_tmp"

  if [[ ! -f "$host_env" ]]; then
    warn "$host_env does not exist; the guest .env was created with defaults and any credentials found in the current shell."
  fi
}

update_local_env() {
  local ip="$1"
  local chromium_binary="$2"
  local provider="$3"
  local env_file="$VM_SERVICE_DIR/.env"

  if [[ "$WRITE_LOCAL_ENV" != "1" ]]; then
    return 0
  fi

  if [[ ! -f "$env_file" ]]; then
    log "Creating local vm-service/.env from .env.example"
    if [[ "$DRY_RUN" == "1" ]]; then
      printf '+ cp %q %q\n' "$VM_SERVICE_DIR/.env.example" "$env_file"
    else
      cp "$VM_SERVICE_DIR/.env.example" "$env_file"
    fi
  fi

  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ update %q with VM_PROVIDER=%q VM_INSTANCE_NAME=%q VM_HOST=%q VM_USER=%q VM_DEPLOY_PATH=%q VM_SERVICE_URL=%q CHROMIUM_BINARY=%q\n' \
      "$env_file" "$provider" "$INSTANCE_NAME" "$ip" "$VM_USER" "$VM_DEPLOY_PATH" "http://$ip:3000" "$chromium_binary"
    return 0
  fi

  upsert_env_value "$env_file" VM_PROVIDER "$provider"
  upsert_env_value "$env_file" VM_INSTANCE_NAME "$INSTANCE_NAME"
  upsert_env_value "$env_file" VM_HOST "$ip"
  upsert_env_value "$env_file" VM_USER "$VM_USER"
  upsert_env_value "$env_file" VM_DEPLOY_PATH "$VM_DEPLOY_PATH"
  upsert_env_value "$env_file" VM_SERVICE_URL "http://$ip:3000"
  upsert_env_value "$env_file" CHROMIUM_BINARY "$chromium_binary"
}

deploy_vm_service() {
  log "Deploying vm-service via deploy.sh"
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ %q\n' "$SCRIPT_DIR/deploy.sh"
    return 0
  fi

  "$SCRIPT_DIR/deploy.sh"
}

run_smoke_test() {
  local ip="$1"
  local url="http://$ip:3000"

  if [[ "$RUN_SMOKE_TEST" != "1" ]]; then
    return 0
  fi

  log "Running VM smoke test against $url"
  if [[ "$DRY_RUN" == "1" ]]; then
    printf '+ VM_SERVICE_URL=%q ' "$url"
    if [[ -n "$EXPECT_VPN_CONNECTED" ]]; then
      printf 'EXPECT_VPN_CONNECTED=%q ' "$EXPECT_VPN_CONNECTED"
    fi
    printf '%q\n' "$SCRIPT_DIR/smoke-test.sh"
    return 0
  fi

  local attempt
  for attempt in 1 2 3 4 5; do
    if VM_SERVICE_URL="$url" EXPECT_VPN_CONNECTED="$EXPECT_VPN_CONNECTED" "$SCRIPT_DIR/smoke-test.sh"; then
      return 0
    fi

    if [[ "$attempt" -lt 5 ]]; then
      warn "smoke test failed on attempt $attempt; retrying in 3s"
      sleep 3
    fi
  done

  warn "smoke test did not pass; showing vm-service status"
  guest_bash "sudo systemctl status vm-service --no-pager || true"
  return 1
}

main() {
  require_command multipass
  require_command npm
  require_command awk
  require_command mktemp
  require_command ssh

  ensure_instance

  local ip
  ip="$(instance_ip)"
  [[ -n "$ip" ]] || die "could not determine guest IP for $INSTANCE_NAME"
  log "Guest IP: $ip"

  local ssh_key_path
  ssh_key_path="$(local_ssh_public_key_path)"
  log "Using local SSH public key: $ssh_key_path"

  ensure_guest_login_user "$ssh_key_path"
  trust_guest_host_key "$ip"

  run_guest_setup

  local chromium_binary
  chromium_binary="$(detect_guest_chromium_binary)"
  [[ -n "$chromium_binary" ]] || die "could not detect Chromium binary inside $INSTANCE_NAME"
  log "Guest Chromium binary: $chromium_binary"

  update_local_env "$ip" "$chromium_binary" "multipass"
  deploy_vm_service
  verify_passwordless_ssh "$ip"
  update_local_env "$ip" "$chromium_binary" "ssh"
  run_smoke_test "$ip"

  cat <<EOF

Bootstrap complete.

Instance:        $INSTANCE_NAME
Guest IP:        $ip
Guest user:      $VM_USER
Deploy path:     $VM_DEPLOY_PATH
Chromium binary: $chromium_binary

Passwordless SSH is enabled for: $VM_USER@$ip

If NordVPN or BBC credentials were missing during provisioning, fix them in
vm-service/.env and rerun this script.
EOF
}

main "$@"