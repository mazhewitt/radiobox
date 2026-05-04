#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env}"
PROVISION_SCRIPT="$SCRIPT_DIR/provision-guest.sh"
REMOTE_PROVISION_SCRIPT="/tmp/radiobox-provision-guest.sh"
REMOTE_GLUETUN_ENV="/tmp/radiobox-gluetun.env"
QUADLET_SOURCE_DIR="$SCRIPT_DIR/quadlets"
REMOTE_QUADLET_DIR="/tmp/radiobox-quadlets"
WAKE_FIXTURE_SOURCE="$REPO_ROOT/sounds/wake-play-radio4.wav"
REMOTE_WAKE_FIXTURE_STAGE="/tmp/radiobox-wake-play-radio4.wav"
WAKE_STOP_FIXTURE_SOURCE="$REPO_ROOT/sounds/wake-stop.wav"
REMOTE_WAKE_STOP_FIXTURE_STAGE="/tmp/radiobox-wake-stop.wav"
DEFAULT_CHROMIUM_IMAGE_TAG="debian-trixie-$(date +%Y%m%d)"
DEFAULT_RESOLVER_IMAGE_TAG="debian-trixie-$(date +%Y%m%d)"
DEFAULT_ORCHESTRATOR_IMAGE_TAG="debian-bookworm-$(date +%Y%m%d)"
DEFAULT_PIPER_IMAGE_TAG="v1.0.0-$(date +%Y%m%d)"
DEFAULT_OLLAMA_PORT="11434"
DEFAULT_OLLAMA_LAN_BRIDGE_PORT="11435"
OLLAMA_LAN_BRIDGE_DIR="${HOME}/.cache/radiobox-agent"

source "$REPO_ROOT/deploy/lib/remote.sh"

if [[ ! -f "$ENV_FILE" ]]; then
  die "$ENV_FILE not found. Copy resolver/.env.example and fill in the VM + Gluetun values first. See deploy/satellite/README.md."
fi

if [[ ! -f "$PROVISION_SCRIPT" ]]; then
  die "$PROVISION_SCRIPT not found. Recreate the guest provisioner before running setup."
fi

VM_PROVIDER="${VM_PROVIDER:-$(read_env_value "$ENV_FILE" VM_PROVIDER || true)}"
VM_INSTANCE_NAME="${VM_INSTANCE_NAME:-$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)}"
VM_HOST="${VM_HOST:-$(read_env_value "$ENV_FILE" VM_HOST || true)}"
VM_USER="${VM_USER:-$(read_env_value "$ENV_FILE" VM_USER || true)}"
VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)}"

resolve_vm_provider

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

derive_laptop_ip_for_vm() {
  local vm_host="$1"

  if [[ "$VM_PROVIDER" == "lima" && ( "$vm_host" == "127.0.0.1" || "$vm_host" == "localhost" ) ]]; then
    # Lima guests reach the macOS host via host.lima.internal, not 127.0.0.1.
    printf 'host.lima.internal\n'
    return 0
  fi

  python3 - "$vm_host" <<'PY'
import socket
import sys

vm_host = sys.argv[1]

sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    sock.connect((vm_host, 1))
    print(sock.getsockname()[0])
finally:
    sock.close()
PY
}

start_ollama_lan_bridge() {
  local listen_port="$1"
  local upstream_host="$2"
  local upstream_port="$3"
  local pid_file="$4"
  local log_file="$5"

  mkdir -p "$OLLAMA_LAN_BRIDGE_DIR"

  nohup python3 -u - "$listen_port" "$upstream_host" "$upstream_port" >"$log_file" 2>&1 <<'PY' &
import socket
import sys
import threading

listen_port = int(sys.argv[1])
upstream_host = sys.argv[2]
upstream_port = int(sys.argv[3])


def pump(src, dst):
    try:
        while True:
            data = src.recv(65536)
            if not data:
                break
            dst.sendall(data)
    except Exception:
        pass
    finally:
        try:
            dst.shutdown(socket.SHUT_WR)
        except Exception:
            pass


def handle_client(client):
    upstream = socket.create_connection((upstream_host, upstream_port), timeout=5)
    t1 = threading.Thread(target=pump, args=(client, upstream), daemon=True)
    t2 = threading.Thread(target=pump, args=(upstream, client), daemon=True)
    t1.start()
    t2.start()
    t1.join()
    t2.join()
    client.close()
    upstream.close()


server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
server.bind(("0.0.0.0", listen_port))
server.listen(50)

print(
    f"radiobox ollama bridge listening on 0.0.0.0:{listen_port} -> {upstream_host}:{upstream_port}",
    flush=True,
)

while True:
    client, _ = server.accept()
    threading.Thread(target=handle_client, args=(client,), daemon=True).start()
PY

  echo "$!" > "$pid_file"
}

ensure_ollama_lan_bridge_if_enabled() {
  local bridge_enabled
  local bridge_port
  local target_url
  local target_host
  local target_port
  local laptop_ip
  local pid_file
  local log_file
  local pid

  bridge_enabled="$(read_env_value "$ENV_FILE" OLLAMA_LAN_BRIDGE_ENABLED || true)"
  if ! is_truthy "$bridge_enabled"; then
    return 0
  fi

  bridge_port="$(read_env_value "$ENV_FILE" OLLAMA_LAN_BRIDGE_PORT || true)"
  bridge_port="${bridge_port:-$DEFAULT_OLLAMA_LAN_BRIDGE_PORT}"

  target_url="$(read_env_value "$ENV_FILE" OLLAMA_LAN_BRIDGE_TARGET_URL || true)"
  target_url="${target_url:-http://127.0.0.1:11434}"

  target_host="${target_url#*://}"
  target_host="${target_host%%/*}"
  target_port="${target_host##*:}"
  target_host="${target_host%%:*}"

  if [[ -z "$target_host" || -z "$target_port" || "$target_host" == "$target_port" ]]; then
    die "OLLAMA_LAN_BRIDGE_TARGET_URL must include host:port (got '$target_url')"
  fi

  if [[ -z "${VM_HOST:-}" ]]; then
    die "OLLAMA_LAN_BRIDGE_ENABLED requires VM_HOST in $ENV_FILE so setup can derive a VM-reachable laptop IP"
  fi

  laptop_ip="$(derive_laptop_ip_for_vm "$VM_HOST")"
  [[ -n "$laptop_ip" ]] || die "could not derive laptop IP for VM host $VM_HOST"

  pid_file="$OLLAMA_LAN_BRIDGE_DIR/ollama-lan-bridge-${bridge_port}.pid"
  log_file="$OLLAMA_LAN_BRIDGE_DIR/ollama-lan-bridge-${bridge_port}.log"

  if [[ -f "$pid_file" ]]; then
    pid="$(cat "$pid_file" 2>/dev/null || true)"
    if [[ -n "$pid" ]] && kill -0 "$pid" 2>/dev/null; then
      log "reusing laptop Ollama LAN bridge on :$bridge_port (pid $pid)"
    else
      rm -f "$pid_file"
    fi
  fi

  if [[ ! -f "$pid_file" ]]; then
    log "starting laptop Ollama LAN bridge on :$bridge_port -> ${target_host}:${target_port}"
    start_ollama_lan_bridge "$bridge_port" "$target_host" "$target_port" "$pid_file" "$log_file"
    sleep 1
  fi

  OLLAMA_BASE_URL_OVERRIDE="http://${laptop_ip}:${bridge_port}"
  log "using bridged OLLAMA_BASE_URL=$OLLAMA_BASE_URL_OVERRIDE"
}

configure_ollama_base_url() {
  local direct_enabled
  local direct_url
  local direct_host
  local direct_port

  direct_url="${RADIOBOX_OLLAMA_BASE_URL:-}"
  if [[ -n "$direct_url" ]]; then
    OLLAMA_BASE_URL_OVERRIDE="$direct_url"
    log "using explicit OLLAMA_BASE_URL=$OLLAMA_BASE_URL_OVERRIDE"
    return 0
  fi

  direct_enabled="${RADIOBOX_OLLAMA_DIRECT:-}"
  if is_truthy "$direct_enabled"; then
    if [[ -z "${VM_HOST:-}" && "$VM_PROVIDER" == "lima" ]]; then
      direct_host="host.lima.internal"
    elif [[ -z "${VM_HOST:-}" ]]; then
      die "RADIOBOX_OLLAMA_DIRECT requires VM_HOST so setup can derive a VM-reachable laptop endpoint"
    else
      direct_host="$(derive_laptop_ip_for_vm "$VM_HOST")"
    fi

    [[ -n "$direct_host" ]] || die "could not derive laptop endpoint for VM host $VM_HOST"

    direct_port="${RADIOBOX_OLLAMA_PORT:-$DEFAULT_OLLAMA_PORT}"
    OLLAMA_BASE_URL_OVERRIDE="http://${direct_host}:${direct_port}"
    log "using direct OLLAMA_BASE_URL=$OLLAMA_BASE_URL_OVERRIDE"
    return 0
  fi

  ensure_ollama_lan_bridge_if_enabled
}

require_satellite_env() {
  local nordlynx_credentials
  local wireguard_key

  nordlynx_credentials="$(read_env_value "$ENV_FILE" NORDLYNX_CREDENTIALS || true)"
  wireguard_key="$(read_env_value "$ENV_FILE" GLUETUN_WIREGUARD_PRIVATE_KEY || true)"

  if [[ -z "$nordlynx_credentials" && -z "$wireguard_key" ]]; then
    die "Set NORDLYNX_CREDENTIALS or GLUETUN_WIREGUARD_PRIVATE_KEY in $ENV_FILE. See deploy/satellite/README.md."
  fi
}

extract_nordlynx_private_key() {
  local credentials_json="$1"

  python3 -c 'import json, sys; raw = sys.argv[1]; start = raw.find("{"); end = raw.rfind("}"); print(json.loads(raw[start:end + 1])["nordlynx_private_key"])' "$credentials_json"
}

build_gluetun_env_file() {
  local tmp
  local key
  local value
  local legacy_orchestrator_url
  local nordlynx_credentials
  local wireguard_key

  tmp="$(mktemp)"

  nordlynx_credentials="$(read_env_value "$ENV_FILE" NORDLYNX_CREDENTIALS || true)"
  wireguard_key="$(read_env_value "$ENV_FILE" GLUETUN_WIREGUARD_PRIVATE_KEY || true)"

  if [[ -n "$nordlynx_credentials" ]]; then
    wireguard_key="$(extract_nordlynx_private_key "$nordlynx_credentials")"
  fi

  [[ -n "$wireguard_key" ]] || die "Could not derive GLUETUN_WIREGUARD_PRIVATE_KEY from $ENV_FILE"

  printf '%s=%q\n' 'GLUETUN_WIREGUARD_PRIVATE_KEY' "$wireguard_key" >> "$tmp"

  for key in GLUETUN_VPN_COUNTRIES GLUETUN_FIREWALL CHROMIUM_IMAGE_TAG RESOLVER_IMAGE_TAG ORCHESTRATOR_IMAGE_TAG PIPER_IMAGE_TAG WAKEWORD_IMAGE_TAG BBC_ID_EMAIL BBC_ID_PASSWORD STORAGE_STATE_PATH BROWSER_BINARY_PATH CDP_URL PORT HOST CDP_PORT RUST_LOG OLLAMA_BASE_URL RESOLVER_URL_FOR_ORCHESTRATOR RADIOBOX_TTS_URL RADIOBOX_TTS_ENABLED RADIOBOX_TTS_TIMEOUT_SECS RADIOBOX_TTS_AUDIO_OUT RADIOBOX_WAKE_MODEL RADIOBOX_WAKE_CAPTURE_MS RADIOBOX_WAKE_CAPTURE_DEVICE RADIOBOX_WAKE_INPUT RADIOBOX_WAKE_FIXTURE_PATH RADIOBOX_WAKE_STOP_FIXTURE_PATH RADIOBOX_WAKE_EARCON_DEVICE RADIOBOX_WAKE_ENABLED RADIOBOX_WAKE_CONFIDENCE; do
    if [[ "$key" == "OLLAMA_BASE_URL" && -n "${OLLAMA_BASE_URL_OVERRIDE:-}" ]]; then
      value="$OLLAMA_BASE_URL_OVERRIDE"
    else
      value="$(read_env_value "$ENV_FILE" "$key" || true)"
    fi

    if [[ -n "$value" ]]; then
      printf '%s=%q\n' "$key" "$value" >> "$tmp"
    fi
  done

  if ! grep -q '^OLLAMA_BASE_URL=' "$tmp" && [[ -n "${OLLAMA_BASE_URL_OVERRIDE:-}" ]]; then
    printf '%s=%q\n' 'OLLAMA_BASE_URL' "$OLLAMA_BASE_URL_OVERRIDE" >> "$tmp"
  fi

  if ! grep -q '^GLUETUN_VPN_COUNTRIES=' "$tmp"; then
    printf '%s=%q\n' 'GLUETUN_VPN_COUNTRIES' 'United Kingdom' >> "$tmp"
  fi

  if ! grep -q '^GLUETUN_FIREWALL=' "$tmp"; then
    printf '%s=%q\n' 'GLUETUN_FIREWALL' 'on' >> "$tmp"
  fi

  if ! grep -q '^CHROMIUM_IMAGE_TAG=' "$tmp"; then
    printf '%s=%q\n' 'CHROMIUM_IMAGE_TAG' "$DEFAULT_CHROMIUM_IMAGE_TAG" >> "$tmp"
  fi

  if ! grep -q '^RESOLVER_IMAGE_TAG=' "$tmp"; then
    printf '%s=%q\n' 'RESOLVER_IMAGE_TAG' "$DEFAULT_RESOLVER_IMAGE_TAG" >> "$tmp"
  fi
  if ! grep -q '^RESOLVER_URL_FOR_ORCHESTRATOR=' "$tmp"; then
    legacy_orchestrator_url="$(read_env_value "$ENV_FILE" RESOLVER_URL_FOR_ORCHESTRATOR || true)"
    printf '%s=%q\n' 'RESOLVER_URL_FOR_ORCHESTRATOR' "${legacy_orchestrator_url:-http://127.0.0.1:3000}" >> "$tmp"
  fi


  if ! grep -q '^ORCHESTRATOR_IMAGE_TAG=' "$tmp"; then
    printf '%s=%q\n' 'ORCHESTRATOR_IMAGE_TAG' "$DEFAULT_ORCHESTRATOR_IMAGE_TAG" >> "$tmp"
  fi

  if ! grep -q '^PIPER_IMAGE_TAG=' "$tmp"; then
    printf '%s=%q\n' 'PIPER_IMAGE_TAG' "$DEFAULT_PIPER_IMAGE_TAG" >> "$tmp"
  fi

  if ! grep -q '^WAKEWORD_IMAGE_TAG=' "$tmp"; then
    printf '%s=%q\n' 'WAKEWORD_IMAGE_TAG' "$DEFAULT_PIPER_IMAGE_TAG" >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_MODEL=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_MODEL' 'hey_jarvis' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_CAPTURE_MS=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_CAPTURE_MS' '4000' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_CAPTURE_DEVICE=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_CAPTURE_DEVICE' 'default' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_INPUT=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_INPUT' 'alsa' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_FIXTURE_PATH=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_FIXTURE_PATH' '/opt/radiobox/fixtures/wake-play-radio4.wav' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_STOP_FIXTURE_PATH=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_STOP_FIXTURE_PATH' '/opt/radiobox/fixtures/wake-stop.wav' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_ENABLED=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_ENABLED' 'true' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_WAKE_CONFIDENCE=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_WAKE_CONFIDENCE' '0.5' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_TTS_URL=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_TTS_URL' 'http://127.0.0.1:8091' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_TTS_ENABLED=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_TTS_ENABLED' 'true' >> "$tmp"
  fi

  if ! grep -q '^RADIOBOX_TTS_TIMEOUT_SECS=' "$tmp"; then
    printf '%s=%q\n' 'RADIOBOX_TTS_TIMEOUT_SECS' '10' >> "$tmp"
  fi

  if ! grep -q '^STORAGE_STATE_PATH=' "$tmp"; then
    printf '%s=%q\n' 'STORAGE_STATE_PATH' '/app/bbc-storage-state.json' >> "$tmp"
  fi

  if ! grep -q '^CDP_URL=' "$tmp"; then
    printf '%s=%q\n' 'CDP_URL' 'http://127.0.0.1:9222' >> "$tmp"
  fi

  if ! grep -q '^PORT=' "$tmp"; then
    printf '%s=%q\n' 'PORT' '3000' >> "$tmp"
  fi

  if ! grep -q '^HOST=' "$tmp"; then
    printf '%s=%q\n' 'HOST' '0.0.0.0' >> "$tmp"
  fi

  if ! grep -q '^CDP_PORT=' "$tmp"; then
    printf '%s=%q\n' 'CDP_PORT' '9222' >> "$tmp"
  fi

  if ! grep -q '^RUST_LOG=' "$tmp"; then
    printf '%s=%q\n' 'RUST_LOG' 'info' >> "$tmp"
  fi

  printf '%s\n' "$tmp"
}

copy_quadlet_sources() {
  local quadlet

  [[ -d "$QUADLET_SOURCE_DIR" ]] || die "$QUADLET_SOURCE_DIR not found. Recreate the Quadlet sources before running setup."

  run_remote_root "rm -rf '$REMOTE_QUADLET_DIR' && install -d -m 755 '$REMOTE_QUADLET_DIR'"

  for quadlet in radiobox-gluetun.container radiobox-bbc-chromium.container radiobox-resolver.container radiobox-orchestrator.container radiobox-piper.container radiobox-wakeword.container; do
    copy_guest_env_file "$QUADLET_SOURCE_DIR/$quadlet" "$REMOTE_QUADLET_DIR/$quadlet" root
  done
}

copy_guest_provision_script() {
  copy_guest_env_file "$PROVISION_SCRIPT" "$REMOTE_PROVISION_SCRIPT" root
  run_remote_root "chmod 755 '$REMOTE_PROVISION_SCRIPT'"
}

copy_wake_fixture() {
  if [[ -f "$WAKE_FIXTURE_SOURCE" ]]; then
    copy_guest_env_file "$WAKE_FIXTURE_SOURCE" "$REMOTE_WAKE_FIXTURE_STAGE" root
  fi

  if [[ -f "$WAKE_STOP_FIXTURE_SOURCE" ]]; then
    copy_guest_env_file "$WAKE_STOP_FIXTURE_SOURCE" "$REMOTE_WAKE_STOP_FIXTURE_STAGE" root
  fi
}

run_guest_provisioner() {
  run_remote_root "bash '$REMOTE_PROVISION_SCRIPT' '$REMOTE_GLUETUN_ENV' '$REMOTE_QUADLET_DIR'"
}

cleanup_guest_temp_files() {
  run_remote_root "rm -rf '$REMOTE_PROVISION_SCRIPT' '$REMOTE_GLUETUN_ENV' '$REMOTE_QUADLET_DIR' '$REMOTE_WAKE_FIXTURE_STAGE' '$REMOTE_WAKE_STOP_FIXTURE_STAGE'"
}

verify_guest() {
  if ! bash "$SCRIPT_DIR/verify.sh"; then
    die "BBC network isolation checks failed after provisioning. Inspect radiobox-gluetun.service and rerun deploy/satellite/setup.sh."
  fi
}

require_satellite_env
configure_ollama_base_url

log "Preparing Gluetun guest env"
guest_env_file="$(build_gluetun_env_file)"
trap 'rm -f "$guest_env_file"' EXIT

log "Copying Gluetun guest env"
copy_guest_env_file "$guest_env_file" "$REMOTE_GLUETUN_ENV" root

log "Copying guest provisioner"
copy_guest_provision_script

log "Copying Quadlet sources"
copy_quadlet_sources

log "Copying wake-word fixture"
copy_wake_fixture

log "Running guest provisioner"
run_guest_provisioner

log "Running satellite verification"
verify_guest

log "Cleaning up guest temp files"
cleanup_guest_temp_files

ok() {
  echo "✓ $*"
}

ok "Satellite setup complete"
