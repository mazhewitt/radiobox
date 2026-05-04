#!/usr/bin/env bash

set -euo pipefail

GLUETUN_TAG="${GLUETUN_TAG:-v3.41.1}"
GLUETUN_PRIMARY_IMAGE="ghcr.io/qdm12/gluetun:${GLUETUN_TAG}"
GLUETUN_FALLBACK_IMAGE="docker.io/qmcgaw/gluetun:${GLUETUN_TAG}"
GLUETUN_LOCAL_IMAGE="localhost/radiobox-gluetun:${GLUETUN_TAG}"
CHROMIUM_IMAGE_REPOSITORY="localhost/radiobox-bbc-chromium"
GLUETUN_SOURCE_ENV="${1:-/tmp/radiobox-gluetun.env}"
QUADLET_SOURCE_DIR="${2:-/tmp/radiobox-quadlets}"
QUADLET_DEST_DIR="/etc/containers/systemd"
GLUETUN_ENV_PATH="/etc/radiobox/gluetun.env"
RESOLVER_ENV_PATH="/etc/radiobox/resolver.env"
RESOLVER_STORAGE_STATE_PATH="/var/lib/radiobox/bbc-storage-state.json"
GLUETUN_CONTAINER_NAME="radiobox-gluetun"
GLUETUN_QUADLET_PATH="${QUADLET_DEST_DIR}/radiobox-gluetun.container"
BBC_CHROMIUM_CONTAINER_NAME="radiobox-bbc-chromium"
BBC_CHROMIUM_QUADLET_PATH="${QUADLET_DEST_DIR}/radiobox-bbc-chromium.container"
RESOLVER_CONTAINER_NAME="radiobox-resolver"
RESOLVER_QUADLET_PATH="${QUADLET_DEST_DIR}/radiobox-resolver.container"
ORCHESTRATOR_CONTAINER_NAME="radiobox-orchestrator"
ORCHESTRATOR_QUADLET_PATH="${QUADLET_DEST_DIR}/radiobox-orchestrator.container"
ORCHESTRATOR_ENV_PATH="/etc/radiobox/orchestrator.env"
PIPER_IMAGE_REPOSITORY="localhost/radiobox-piper"
PIPER_CONTAINER_NAME="radiobox-piper"
PIPER_QUADLET_PATH="${QUADLET_DEST_DIR}/radiobox-piper.container"
PIPER_ENV_PATH="/etc/radiobox/piper.env"
WAKEWORD_IMAGE_REPOSITORY="localhost/radiobox-wakeword"
WAKEWORD_CONTAINER_NAME="radiobox-wakeword"
WAKEWORD_QUADLET_PATH="${QUADLET_DEST_DIR}/radiobox-wakeword.container"
WAKEWORD_ENV_PATH="/etc/radiobox/wakeword.env"
PIPER_LISTEN_ADDR="127.0.0.1:8091"
PIPER_HEALTH_URL="http://${PIPER_LISTEN_ADDR}/health"
RESOLVER_AUDIO_OUT_DETECTED="null"
LEGACY_GLUETUN_UNIT_PATH="/etc/systemd/system/radiobox-gluetun.service"
LEGACY_BBC_CHROMIUM_UNIT_PATH="/etc/systemd/system/radiobox-bbc-chromium.service"
LEGACY_RESOLVER_UNIT_PATH="/etc/systemd/system/resolver.service"
LEGACY_QUADLET_GLUETUN_PATH="${QUADLET_DEST_DIR}/gluetun.container"
LEGACY_QUADLET_BBC_CHROMIUM_PATH="${QUADLET_DEST_DIR}/bbc-chromium.container"
LEGACY_QUADLET_RESOLVER_PATH="${QUADLET_DEST_DIR}/resolver.container"
LEGACY_RADIOBOX_RESOLVER_QUADLET_PATH="${QUADLET_DEST_DIR}/radiobox-vm-service.container"
LEGACY_RADIOBOX_RESOLVER_ENV_PATH="/etc/radiobox/vm-service.env"
LEGACY_RADIOBOX_RESOLVER_UNIT="radiobox-vm-service.service"
LEGACY_RADIOBOX_RESOLVER_IMAGE_PREFIX="localhost/radiobox-vm-service:"
BBC_NETNS_UNIT_PATH="/etc/systemd/system/radiobox-bbc-netns.service"
BBC_NETNS_BIND_HELPER_PATH="/usr/local/lib/radiobox-bbc-netns/bind-bbc-netns.sh"
BBC_SOCKS_HELPER_PATH="/usr/local/lib/radiobox-bbc-netns/bbc-socks.sh"
BBC_SOCKS_UNIT_PATH="/etc/systemd/system/radiobox-bbc-socks.service"
BBC_SOCKS_PORT="${BBC_SOCKS_PORT:-1080}"
BBC_SOCKS_RELAY_HELPER_PATH="/usr/local/lib/radiobox-bbc-netns/bbc-socks-relay.sh"
BBC_SOCKS_RELAY_UNIT_PATH="/etc/systemd/system/radiobox-bbc-socks-relay.service"
BBC_CDP_RELAY_HELPER_PATH="/usr/local/lib/radiobox-bbc-netns/bbc-cdp-relay.sh"
BBC_CDP_RELAY_UNIT_PATH="/etc/systemd/system/radiobox-bbc-cdp-relay.service"
NORD_STATE_SNAPSHOT="/var/lib/radiobox/pre-slice-2-nordvpn-state.txt"
BBC_CDP_PORT="9222"

log() {
  printf '→ %s\n' "$*"
}

ok() {
  printf '✓ %s\n' "$*"
}

skip() {
  printf '✓ skipped (%s)\n' "$*"
}

die() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

ensure_csv_port() {
  local existing="${1:-}"
  local port="$2"
  local entry

  if [[ -z "$existing" ]]; then
    printf '%s' "$port"
    return 0
  fi

  IFS=',' read -r -a entries <<< "$existing"
  for entry in "${entries[@]}"; do
    if [[ "$entry" == "$port" ]]; then
      printf '%s' "$existing"
      return 0
    fi
  done

  printf '%s,%s' "$existing" "$port"
}

assert_root() {
  if [[ "$(id -u)" -ne 0 ]]; then
    die "deploy/satellite/provision-guest.sh must run as root on the guest"
  fi
}

require_commands() {
  local missing=()

  command -v curl >/dev/null 2>&1 || missing+=(curl)
  command -v ip >/dev/null 2>&1 || missing+=(iproute2)
  command -v stat >/dev/null 2>&1 || missing+=(stat)

  if (( ${#missing[@]} > 0 )); then
    die "missing required command(s): ${missing[*]}"
  fi
}

write_if_different() {
  local destination="$1"
  local mode="$2"
  local tmp

  tmp="$(mktemp)"
  cat > "$tmp"

  if [[ -f "$destination" ]] && cmp -s "$tmp" "$destination"; then
    rm -f "$tmp"
    WRITE_CHANGED=0
    return 0
  fi

  install -D -m "$mode" "$tmp" "$destination"
  rm -f "$tmp"
  WRITE_CHANGED=1
}

install_quadlet_unit() {
  local source_path="$1"
  local destination_path="$2"
  local label="$3"
  local tmp
  local replacement
  local token
  local value

  [[ -f "$source_path" ]] || die "Quadlet source not found: $source_path"

  tmp="$(mktemp)"
  cp "$source_path" "$tmp"

  shift 3
  for replacement in "$@"; do
    token="${replacement%%=*}"
    value="${replacement#*=}"
    sed -i.bak "s|${token}|${value}|g" "$tmp"
    rm -f "$tmp.bak"
  done

  if [[ -f "$destination_path" ]] && cmp -s "$tmp" "$destination_path"; then
    rm -f "$tmp"
    WRITE_CHANGED=0
    skip "$label already current"
    return 0
  fi

  log "writing $label"
  install -D -m 644 "$tmp" "$destination_path"
  rm -f "$tmp"
  WRITE_CHANGED=1
  ok "updated $destination_path"
}

service_exists() {
  local unit="$1"
  systemctl list-unit-files "$unit" --no-legend 2>/dev/null | grep -q "^${unit}"
}

service_enabled() {
  local unit="$1"
  systemctl is-enabled --quiet "$unit"
}

service_active() {
  local unit="$1"
  systemctl is-active --quiet "$unit"
}

route_uses_vpn_interface() {
  local route_line="$1"
  [[ "$route_line" =~ (nordlynx|wg|tun) ]]
}

stop_legacy_resolver_for_cdp_cutover() {
  local unit="resolver.service"

  if service_exists "$unit" && service_active "$unit"; then
    log "stopping $unit before publishing CDP through Gluetun"
    systemctl stop "$unit"
    ok "stopped $unit"
  else
    skip "$unit already stopped"
  fi

  # In Quadlet mode, 127.0.0.1:9222 is published by the Gluetun unit itself.
  # Do not kill listener pids here; restarting Gluetun/Chromium handles cutover.
  skip "CDP listener PID cleanup is not needed under Quadlet-managed services"
}

snapshot_default_route() {
  ip route show default | head -n 1
}

load_operator_env() {
  [[ -f "$GLUETUN_SOURCE_ENV" ]] || die "guest env file not found: $GLUETUN_SOURCE_ENV"

  set -a
  # shellcheck disable=SC1090
  source "$GLUETUN_SOURCE_ENV"
  set +a

  : "${GLUETUN_WIREGUARD_PRIVATE_KEY:?GLUETUN_WIREGUARD_PRIVATE_KEY must be set in $GLUETUN_SOURCE_ENV}"
  : "${GLUETUN_FIREWALL:?GLUETUN_FIREWALL must be set in $GLUETUN_SOURCE_ENV}"

  GLUETUN_VPN_COUNTRIES="${GLUETUN_VPN_COUNTRIES:-United Kingdom}"
  GLUETUN_FIREWALL_INPUT_PORTS="$(ensure_csv_port "${GLUETUN_FIREWALL_INPUT_PORTS:-}" "$BBC_CDP_PORT")"
  GLUETUN_FIREWALL_INPUT_PORTS="$(ensure_csv_port "${GLUETUN_FIREWALL_INPUT_PORTS}" "$PORT")"
  CHROMIUM_IMAGE_TAG="${CHROMIUM_IMAGE_TAG:-debian-trixie-$(date +%Y%m%d)}"
  CHROMIUM_IMAGE_REF="${CHROMIUM_IMAGE_REPOSITORY}:${CHROMIUM_IMAGE_TAG}"
  RESOLVER_IMAGE_TAG="${RESOLVER_IMAGE_TAG:-debian-trixie-$(date +%Y%m%d)}"
  RESOLVER_IMAGE_REF="localhost/radiobox-resolver:${RESOLVER_IMAGE_TAG}"
  ORCHESTRATOR_IMAGE_TAG="${ORCHESTRATOR_IMAGE_TAG:-debian-bookworm-$(date +%Y%m%d)}"
  ORCHESTRATOR_IMAGE_REF="localhost/radiobox-orchestrator:${ORCHESTRATOR_IMAGE_TAG}"
  RUST_LOG="${RUST_LOG:-info}"
  PIPER_IMAGE_TAG="${PIPER_IMAGE_TAG:-v1.0.0-$(date +%Y%m%d)}"
  PIPER_IMAGE_REF="${PIPER_IMAGE_REPOSITORY}:${PIPER_IMAGE_TAG}"
  WAKEWORD_IMAGE_TAG="${WAKEWORD_IMAGE_TAG:-v1.0.0-$(date +%Y%m%d)}"
  WAKEWORD_IMAGE_REF="${WAKEWORD_IMAGE_REPOSITORY}:${WAKEWORD_IMAGE_TAG}"
  OLLAMA_BASE_URL="${OLLAMA_BASE_URL:-http://REPLACE_WITH_OLLAMA_LAN_IP:11434}"
  legacy_resolver_url="${RESOLVER_URL_FOR_ORCHESTRATOR:-}"
  RESOLVER_URL_FOR_ORCHESTRATOR="${RESOLVER_URL_FOR_ORCHESTRATOR:-${legacy_resolver_url:-http://127.0.0.1:3000}}"
  RADIOBOX_TTS_URL="${RADIOBOX_TTS_URL:-http://${PIPER_LISTEN_ADDR}}"
  RADIOBOX_TTS_ENABLED="${RADIOBOX_TTS_ENABLED:-true}"
  RADIOBOX_TTS_TIMEOUT_SECS="${RADIOBOX_TTS_TIMEOUT_SECS:-10}"
  RADIOBOX_WAKE_MODEL="${RADIOBOX_WAKE_MODEL:-hey_jarvis}"
  RADIOBOX_WAKE_CAPTURE_MS="${RADIOBOX_WAKE_CAPTURE_MS:-4000}"
  RADIOBOX_WAKE_CAPTURE_DEVICE="${RADIOBOX_WAKE_CAPTURE_DEVICE:-default}"
  RADIOBOX_WAKE_INPUT="${RADIOBOX_WAKE_INPUT:-alsa}"
  RADIOBOX_WAKE_FIXTURE_PATH="${RADIOBOX_WAKE_FIXTURE_PATH:-/opt/radiobox/fixtures/wake-play-radio4.wav}"
  RADIOBOX_WAKE_STOP_FIXTURE_PATH="${RADIOBOX_WAKE_STOP_FIXTURE_PATH:-/opt/radiobox/fixtures/wake-stop.wav}"
  RADIOBOX_WAKE_EARCON_DEVICE="${RADIOBOX_WAKE_EARCON_DEVICE:-}"
  RADIOBOX_WAKE_ENABLED="${RADIOBOX_WAKE_ENABLED:-true}"
  RADIOBOX_WAKE_CONFIDENCE="${RADIOBOX_WAKE_CONFIDENCE:-0.5}"
  STORAGE_STATE_PATH="${STORAGE_STATE_PATH:-/app/bbc-storage-state.json}"
  CDP_URL="${CDP_URL:-http://127.0.0.1:${BBC_CDP_PORT}}"
  PORT="${PORT:-3000}"
  HOST="${HOST:-0.0.0.0}"
  CDP_PORT="${CDP_PORT:-${BBC_CDP_PORT}}"
  BROWSER_BINARY_PATH="${BROWSER_BINARY_PATH:-/usr/bin/chromium}"

  if [[ "$GLUETUN_FIREWALL" != "on" ]]; then
    die "GLUETUN_FIREWALL must be 'on' for the bbc netns kill-switch"
  fi
}

detect_orchestrator_audio_backend() {
  if [[ -c /dev/snd/controlC0 ]]; then
    RESOLVER_AUDIO_OUT_DETECTED="alsa"
    ok "detected ALSA backend; enabling resolver and Piper ALSA output"
    return 0
  fi

  RESOLVER_AUDIO_OUT_DETECTED="null"
  skip "ALSA backend not detected; resolver and Piper will use null audio output"
}

host_audio_device_directive() {
  if [[ -c /dev/snd/controlC0 ]]; then
    printf 'AddDevice=/dev/snd'
  else
    printf '# AddDevice omitted: host exposes no /dev/snd'
  fi
}

build_wakeword_audio_group_directive() {
  if [[ -c /dev/snd/controlC0 ]]; then
    printf 'GroupAdd=audio'
  else
    printf '# GroupAdd omitted: no capture hardware on this host'
  fi
}

ensure_chromium_image_present() {
  if podman image exists "$CHROMIUM_IMAGE_REF"; then
    skip "Chromium image already present ($CHROMIUM_IMAGE_REF)"
    return 0
  fi

  die "Chromium image not present on the guest: $CHROMIUM_IMAGE_REF. Run deploy/satellite/build-and-push-chromium.sh first."
}

ensure_resolver_image_present() {
  if podman image exists "$RESOLVER_IMAGE_REF"; then
    skip "resolver image already present ($RESOLVER_IMAGE_REF)"
    return 0
  fi

  die "resolver image not present on the guest: $RESOLVER_IMAGE_REF. Run deploy/satellite/build-and-push-resolver.sh first."
}

ensure_orchestrator_image_present() {
  if podman image exists "$ORCHESTRATOR_IMAGE_REF"; then
    skip "orchestrator image already present ($ORCHESTRATOR_IMAGE_REF)"
    return 0
  fi

  die "orchestrator image not present on the guest: $ORCHESTRATOR_IMAGE_REF. Run deploy/satellite/build-and-push-orchestrator.sh first."
}

ensure_podman() {
  if command -v podman >/dev/null 2>&1; then
    skip "podman already installed"
    return 0
  fi

  log "installing podman"
  apt-get update
  apt-get install -y podman uidmap
  ok "installed podman"
}

ensure_bridge_packages() {
  local missing=()

  command -v microsocks >/dev/null 2>&1 || missing+=(microsocks)
  command -v socat >/dev/null 2>&1 || missing+=(socat)

  if (( ${#missing[@]} == 0 )); then
    skip "bbc SOCKS bridge packages already installed"
    return 0
  fi

  log "installing bbc SOCKS bridge packages"
  apt-get update
  apt-get install -y microsocks socat
  ok "installed bbc SOCKS bridge packages"
}

ensure_gluetun_image() {
  if podman image exists "$GLUETUN_LOCAL_IMAGE"; then
    skip "gluetun image already present ($GLUETUN_LOCAL_IMAGE)"
    return 0
  fi

  log "pulling Gluetun image from GHCR"
  if podman pull "$GLUETUN_PRIMARY_IMAGE"; then
    podman tag "$GLUETUN_PRIMARY_IMAGE" "$GLUETUN_LOCAL_IMAGE"
    ok "pulled Gluetun image from GHCR and tagged $GLUETUN_LOCAL_IMAGE"
    return 0
  fi

  log "GHCR pull failed, falling back to Docker Hub"
  podman pull "$GLUETUN_FALLBACK_IMAGE"
  podman tag "$GLUETUN_FALLBACK_IMAGE" "$GLUETUN_LOCAL_IMAGE"
  ok "pulled Gluetun image from Docker Hub and tagged $GLUETUN_LOCAL_IMAGE"
}

ensure_gluetun_env_file() {
  local write_changed

  write_if_different "$GLUETUN_ENV_PATH" 600 <<EOF
VPN_SERVICE_PROVIDER=nordvpn
VPN_TYPE=wireguard
WIREGUARD_PRIVATE_KEY=${GLUETUN_WIREGUARD_PRIVATE_KEY}
SERVER_COUNTRIES=${GLUETUN_VPN_COUNTRIES}
FIREWALL=on
GLUETUN_FIREWALL=${GLUETUN_FIREWALL}
FIREWALL_INPUT_PORTS=${GLUETUN_FIREWALL_INPUT_PORTS}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing Gluetun env file"
    ok "updated $GLUETUN_ENV_PATH"
    GLUETUN_ENV_CHANGED=1
  else
    skip "gluetun env file already current"
    GLUETUN_ENV_CHANGED=0
  fi
}

ensure_resolver_env_file() {
  local write_changed

  # Slice 7: RADIOBOX_AUDIO_OUT defaults from the same /dev/snd/controlC0 probe
  # used to gate orchestrator playback — `alsa` when the host exposes a real
  # ALSA card (qemu Lima dev VM with audio.device: coreaudio, Pi at slice 10),
  # `null` otherwise (vz Lima, legacy SSH targets, CI). Operator can override
  # by exporting RADIOBOX_AUDIO_OUT before running setup.sh.
  RADIOBOX_AUDIO_OUT="${RADIOBOX_AUDIO_OUT:-${RESOLVER_AUDIO_OUT_DETECTED}}"

  write_if_different "$RESOLVER_ENV_PATH" 640 <<EOF
BBC_ID_EMAIL=${BBC_ID_EMAIL:-}
BBC_ID_PASSWORD=${BBC_ID_PASSWORD:-}
STORAGE_STATE_PATH=${STORAGE_STATE_PATH}
BROWSER_BINARY_PATH=${BROWSER_BINARY_PATH}
CDP_URL=${CDP_URL}
PORT=${PORT}
HOST=${HOST}
CDP_PORT=${CDP_PORT}
RADIOBOX_AUDIO_OUT=${RADIOBOX_AUDIO_OUT}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing resolver env file"
    ok "updated $RESOLVER_ENV_PATH"
    RESOLVER_ENV_CHANGED=1
  else
    skip "resolver env file already current"
    RESOLVER_ENV_CHANGED=0
  fi
}

ensure_resolver_storage_state_file() {
  local default_storage_state='{"cookies":[],"origins":[]}'

  install -d -m 755 /var/lib/radiobox

  if [[ -f "$RESOLVER_STORAGE_STATE_PATH" ]]; then
    if [[ ! -s "$RESOLVER_STORAGE_STATE_PATH" ]]; then
      log "initializing empty resolver storage state file"
      printf '%s\n' "$default_storage_state" > "$RESOLVER_STORAGE_STATE_PATH"
      chmod 640 "$RESOLVER_STORAGE_STATE_PATH"
      ok "initialized $RESOLVER_STORAGE_STATE_PATH"
      return 0
    fi

    chmod 640 "$RESOLVER_STORAGE_STATE_PATH"
    skip "resolver storage state file already present"
    return 0
  fi

  log "creating resolver storage state file"
  printf '%s\n' "$default_storage_state" > "$RESOLVER_STORAGE_STATE_PATH"
  chmod 640 "$RESOLVER_STORAGE_STATE_PATH"
  ok "created $RESOLVER_STORAGE_STATE_PATH"
}

ensure_bbc_netns_mountpoint() {
  install -d -m 755 /var/run/netns

  if [[ -e /var/run/netns/bbc ]]; then
    skip "bbc netns mountpoint already present"
    return 0
  fi

  log "creating bbc netns mountpoint"
  install -m 644 /dev/null /var/run/netns/bbc
  ok "created /var/run/netns/bbc"
}

ensure_bbc_netns_bind_helper() {
  local write_changed

  write_if_different "$BBC_NETNS_BIND_HELPER_PATH" 755 <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

  GLUETUN_CONTAINER_NAME="radiobox-gluetun"

container_pid=""
target_inode=""

for _ in $(seq 1 20); do
  container_pid="$(podman inspect -f '{{.State.Pid}}' ${GLUETUN_CONTAINER_NAME} 2>/dev/null || true)"

  if [[ -n "$container_pid" && "$container_pid" != "0" && -e "/proc/${container_pid}/ns/net" ]]; then
    target_inode="$(stat -Lc '%i' "/proc/${container_pid}/ns/net" 2>/dev/null || true)"
    if [[ -n "$target_inode" ]]; then
      break
    fi
  fi

  sleep 0.5
done

if [[ -z "$container_pid" || "$container_pid" == "0" || -z "$target_inode" ]]; then
  echo "${GLUETUN_CONTAINER_NAME} replacement container did not expose a live network namespace within 10s" >&2
  exit 1
fi

mkdir -p /var/run/netns

for _ in $(seq 1 20); do
  current_inode="$(stat -Lc '%i' /var/run/netns/bbc 2>/dev/null || true)"

  if [[ -n "$current_inode" && "$current_inode" == "$target_inode" ]]; then
    exit 0
  fi

  if [[ -e /var/run/netns/bbc ]]; then
    umount /var/run/netns/bbc 2>/dev/null || umount -l /var/run/netns/bbc 2>/dev/null || true
    rm -f /var/run/netns/bbc
  fi

  if ip netns attach bbc "$container_pid" 2>/dev/null; then
    current_inode="$(stat -Lc '%i' /var/run/netns/bbc 2>/dev/null || true)"
    if [[ -n "$current_inode" && "$current_inode" == "$target_inode" ]]; then
      exit 0
    fi
  fi

  sleep 0.5
done

echo "bbc netns did not rebind to ${GLUETUN_CONTAINER_NAME} pid ${container_pid} within 10s" >&2
exit 1
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing bbc netns bind helper"
    ok "updated $BBC_NETNS_BIND_HELPER_PATH"
    BBC_NETNS_HELPER_CHANGED=1
  else
    skip "bbc netns bind helper already current"
    BBC_NETNS_HELPER_CHANGED=0
  fi
}

ensure_gluetun_quadlet() {
  install_quadlet_unit \
    "$QUADLET_SOURCE_DIR/radiobox-gluetun.container" \
    "$GLUETUN_QUADLET_PATH" \
    "radiobox-gluetun.container" \
    "__GLUETUN_IMAGE_TAG__=${GLUETUN_TAG}"
  GLUETUN_UNIT_CHANGED="$WRITE_CHANGED"
}

ensure_bbc_chromium_quadlet() {
  install_quadlet_unit \
    "$QUADLET_SOURCE_DIR/radiobox-bbc-chromium.container" \
    "$BBC_CHROMIUM_QUADLET_PATH" \
    "radiobox-bbc-chromium.container" \
    "__CHROMIUM_IMAGE_TAG__=${CHROMIUM_IMAGE_TAG}"
  BBC_CHROMIUM_UNIT_CHANGED="$WRITE_CHANGED"
}

ensure_resolver_quadlet() {
  local resolver_audio_device_directive
  resolver_audio_device_directive="$(host_audio_device_directive)"

  install_quadlet_unit \
    "$QUADLET_SOURCE_DIR/radiobox-resolver.container" \
    "$RESOLVER_QUADLET_PATH" \
    "radiobox-resolver.container" \
    "__RESOLVER_IMAGE_TAG__=${RESOLVER_IMAGE_TAG}" \
    "__RESOLVER_AUDIO_DEVICE_DIRECTIVE__=${resolver_audio_device_directive}"
  RESOLVER_QUADLET_CHANGED="$WRITE_CHANGED"
}

ensure_orchestrator_quadlet() {
  install_quadlet_unit \
    "$QUADLET_SOURCE_DIR/radiobox-orchestrator.container" \
    "$ORCHESTRATOR_QUADLET_PATH" \
    "radiobox-orchestrator.container" \
    "__ORCHESTRATOR_IMAGE_TAG__=${ORCHESTRATOR_IMAGE_TAG}"
  ORCHESTRATOR_QUADLET_CHANGED="$WRITE_CHANGED"
}

ensure_orchestrator_env_file() {
  local write_changed

  write_if_different "$ORCHESTRATOR_ENV_PATH" 640 <<EOF
RADIOBOX_HTTP_LISTEN=0.0.0.0:8080
OLLAMA_BASE_URL=${OLLAMA_BASE_URL}
RESOLVER_URL=${RESOLVER_URL_FOR_ORCHESTRATOR}
RUST_LOG=${RUST_LOG}
RADIOBOX_TTS_URL=${RADIOBOX_TTS_URL}
RADIOBOX_TTS_ENABLED=${RADIOBOX_TTS_ENABLED}
RADIOBOX_TTS_TIMEOUT_SECS=${RADIOBOX_TTS_TIMEOUT_SECS}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing orchestrator env file"
    ok "updated $ORCHESTRATOR_ENV_PATH"
    ORCHESTRATOR_ENV_CHANGED=1
  else
    skip "orchestrator env file already current"
    ORCHESTRATOR_ENV_CHANGED=0
  fi
}

orchestrator_ready() {
  curl -sf http://127.0.0.1:8080/health >/dev/null 2>&1
}

piper_ready() {
  curl -sf "$PIPER_HEALTH_URL" >/dev/null 2>&1
}

ensure_piper_image_present() {
  if podman image exists "$PIPER_IMAGE_REF"; then
    skip "Piper image already present ($PIPER_IMAGE_REF)"
    return 0
  fi

  die "Piper image not present on the guest: $PIPER_IMAGE_REF. Run deploy/satellite/build-and-push-piper.sh first."
}

ensure_wakeword_image_present() {
  if podman image exists "$WAKEWORD_IMAGE_REF"; then
    skip "wakeword image already present ($WAKEWORD_IMAGE_REF)"
    return 0
  fi

  die "wakeword image not present on the guest: $WAKEWORD_IMAGE_REF. Run deploy/satellite/build-and-push-wakeword.sh first."
}

ensure_piper_env_file() {
  local write_changed
  local audio_out_detected="null"

  # Detect audio backend - same logic as orchestrator
  if [[ -c /dev/snd/controlC0 ]]; then
    audio_out_detected="alsa"
    ok "detected ALSA backend; Piper will use audio output"
  else
    skip "ALSA backend not detected; Piper will run in null mode (synthesis only)"
  fi

  RADIOBOX_TTS_AUDIO_OUT="${RADIOBOX_TTS_AUDIO_OUT:-$audio_out_detected}"

  write_if_different "$PIPER_ENV_PATH" 640 <<EOF
RADIOBOX_TTS_LISTEN=${PIPER_LISTEN_ADDR}
RADIOBOX_TTS_AUDIO_OUT=${RADIOBOX_TTS_AUDIO_OUT}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing Piper env file"
    ok "updated $PIPER_ENV_PATH"
    PIPER_ENV_CHANGED=1
  else
    skip "Piper env file already current"
    PIPER_ENV_CHANGED=0
  fi
}

ensure_wakeword_env_file() {
  local write_changed

  write_if_different "$WAKEWORD_ENV_PATH" 640 <<EOF
RADIOBOX_ORCHESTRATOR_URL=http://127.0.0.1:8080
RADIOBOX_WAKE_MODEL=${RADIOBOX_WAKE_MODEL}
RADIOBOX_WAKE_CAPTURE_MS=${RADIOBOX_WAKE_CAPTURE_MS}
RADIOBOX_WAKE_CAPTURE_DEVICE=${RADIOBOX_WAKE_CAPTURE_DEVICE}
RADIOBOX_WAKE_INPUT=${RADIOBOX_WAKE_INPUT}
RADIOBOX_WAKE_FIXTURE_PATH=${RADIOBOX_WAKE_FIXTURE_PATH}
RADIOBOX_WAKE_STOP_FIXTURE_PATH=${RADIOBOX_WAKE_STOP_FIXTURE_PATH}
RADIOBOX_WAKE_EARCON_DEVICE=${RADIOBOX_WAKE_EARCON_DEVICE}
RADIOBOX_WAKE_ENABLED=${RADIOBOX_WAKE_ENABLED}
RADIOBOX_WAKE_CONFIDENCE=${RADIOBOX_WAKE_CONFIDENCE}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing wakeword env file"
    ok "updated $WAKEWORD_ENV_PATH"
    WAKEWORD_ENV_CHANGED=1
  else
    skip "wakeword env file already current"
    WAKEWORD_ENV_CHANGED=0
  fi
}

ensure_piper_quadlet() {
  local piper_audio_device_directive
  piper_audio_device_directive="$(host_audio_device_directive)"

  install_quadlet_unit \
    "$QUADLET_SOURCE_DIR/radiobox-piper.container" \
    "$PIPER_QUADLET_PATH" \
    "radiobox-piper.container" \
    "__PIPER_IMAGE_TAG__=${PIPER_IMAGE_TAG}" \
    "__PIPER_AUDIO_DEVICE_DIRECTIVE__=${piper_audio_device_directive}"
  PIPER_QUADLET_CHANGED="$WRITE_CHANGED"
}

ensure_wakeword_quadlet() {
  local wakeword_audio_device_directive
  local wakeword_audio_group_directive
  wakeword_audio_device_directive="$(host_audio_device_directive)"
  wakeword_audio_group_directive="$(build_wakeword_audio_group_directive)"

  install_quadlet_unit \
    "$QUADLET_SOURCE_DIR/radiobox-wakeword.container" \
    "$WAKEWORD_QUADLET_PATH" \
    "radiobox-wakeword.container" \
    "__WAKEWORD_IMAGE_TAG__=${WAKEWORD_IMAGE_TAG}" \
    "__WAKEWORD_AUDIO_DEVICE_DIRECTIVE__=${wakeword_audio_device_directive}" \
    "__WAKEWORD_AUDIO_GROUP_DIRECTIVE__=${wakeword_audio_group_directive}"
  WAKEWORD_QUADLET_CHANGED="$WRITE_CHANGED"
}

ensure_wakeword_fixture() {
  local play_stage_path="/tmp/radiobox-wake-play-radio4.wav"
  local play_dest_path="/opt/radiobox/fixtures/wake-play-radio4.wav"
  local stop_stage_path="/tmp/radiobox-wake-stop.wav"
  local stop_dest_path="${RADIOBOX_WAKE_STOP_FIXTURE_PATH}"

  install -d -m 755 /opt/radiobox/fixtures

  if [[ -f "$play_stage_path" ]]; then
    if [[ -f "$play_dest_path" ]] && cmp -s "$play_stage_path" "$play_dest_path"; then
      skip "wakeword fixture already current at $play_dest_path"
    else
      install -m 644 -o root -g root "$play_stage_path" "$play_dest_path"
      ok "installed wakeword fixture at $play_dest_path"
    fi
  else
    skip "wakeword fixture not staged at $play_stage_path; play-fixture probe will be skipped"
  fi

  if [[ -f "$stop_stage_path" ]]; then
    if [[ -f "$stop_dest_path" ]] && cmp -s "$stop_stage_path" "$stop_dest_path"; then
      skip "wakeword stop fixture already current at $stop_dest_path"
    else
      install -m 644 -o root -g root "$stop_stage_path" "$stop_dest_path"
      ok "installed wakeword stop fixture at $stop_dest_path"
    fi
  else
    skip "wakeword stop fixture not staged at $stop_stage_path; stop-fixture e2e will be skipped"
  fi

  rm -f "$play_stage_path" "$stop_stage_path"
}

ensure_orchestrator_running() {
  if ! service_exists radiobox-orchestrator.service; then
    log "reloading systemd units for radiobox-orchestrator.service"
    systemctl daemon-reload
    ok "reloaded systemd units"
  fi

  if ! service_enabled radiobox-orchestrator.service; then
    log "enabling radiobox-orchestrator.service"
    systemctl enable radiobox-orchestrator.service >/dev/null
    ok "enabled radiobox-orchestrator.service"
  else
    skip "radiobox-orchestrator.service already enabled"
  fi

  if [[ "$ORCHESTRATOR_QUADLET_CHANGED" == "0" && "$ORCHESTRATOR_ENV_CHANGED" == "0" ]] && orchestrator_ready; then
    skip "orchestrator container already running"
    return 0
  fi

  log "starting orchestrator container"
  systemctl reset-failed radiobox-orchestrator.service >/dev/null 2>&1 || true
  systemctl restart radiobox-orchestrator.service

  for _ in $(seq 1 30); do
    if orchestrator_ready; then
      ok "orchestrator is serving /health on 127.0.0.1:8080"
      return 0
    fi
    sleep 1
  done

  journalctl -u radiobox-orchestrator.service -n 50 --no-pager >&2 || true
  podman logs ${ORCHESTRATOR_CONTAINER_NAME} >&2 || true
  die "radiobox-orchestrator.service did not make /health reachable on 127.0.0.1:8080"
}

ensure_wakeword_running() {
  if ! service_exists radiobox-wakeword.service; then
    log "reloading systemd units for radiobox-wakeword.service"
    systemctl daemon-reload
    ok "reloaded systemd units"
  fi

  if ! service_enabled radiobox-wakeword.service; then
    log "enabling radiobox-wakeword.service"
    systemctl enable radiobox-wakeword.service >/dev/null
    ok "enabled radiobox-wakeword.service"
  else
    skip "radiobox-wakeword.service already enabled"
  fi

  if [[ "$WAKEWORD_QUADLET_CHANGED" == "0" && "$WAKEWORD_ENV_CHANGED" == "0" ]] && service_active radiobox-wakeword.service; then
    skip "wakeword container already running"
    return 0
  fi

  log "starting wakeword container"
  systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1 || true
  systemctl restart radiobox-wakeword.service

  for _ in $(seq 1 15); do
    if service_active radiobox-wakeword.service; then
      ok "wakeword service is active"
      return 0
    fi
    sleep 1
  done

  journalctl -u radiobox-wakeword.service -n 50 --no-pager >&2 || true
  podman logs ${WAKEWORD_CONTAINER_NAME} >&2 || true
  die "radiobox-wakeword.service did not become active"
}

ensure_piper_running() {
  if ! service_exists radiobox-piper.service; then
    log "reloading systemd units for radiobox-piper.service"
    systemctl daemon-reload
    ok "reloaded systemd units"
  fi

  if ! service_enabled radiobox-piper.service; then
    log "enabling radiobox-piper.service"
    systemctl enable radiobox-piper.service >/dev/null
    ok "enabled radiobox-piper.service"
  else
    skip "radiobox-piper.service already enabled"
  fi

  if [[ "$PIPER_QUADLET_CHANGED" == "0" && "$PIPER_ENV_CHANGED" == "0" ]] && piper_ready; then
    skip "Piper container already running"
    return 0
  fi

  log "starting Piper container"
  systemctl reset-failed radiobox-piper.service >/dev/null 2>&1 || true
  systemctl restart radiobox-piper.service

  for _ in $(seq 1 30); do
    if piper_ready; then
      ok "Piper is serving /health on ${PIPER_LISTEN_ADDR}"
      return 0
    fi
    sleep 1
  done

  journalctl -u radiobox-piper.service -n 50 --no-pager >&2 || true
  podman logs ${PIPER_CONTAINER_NAME} >&2 || true
  die "radiobox-piper.service did not make /health reachable on ${PIPER_LISTEN_ADDR}"
}

remove_legacy_service_unit() {
  local unit_path="$1"

  if [[ -e "$unit_path" ]]; then
    log "removed legacy $unit_path"
    rm -f "$unit_path"
    ok "removed $unit_path"
    LEGACY_UNIT_FILES_CHANGED=1
  else
    skip "legacy $unit_path already absent"
  fi
}

remove_legacy_quadlet_source() {
  local quadlet_path="$1"

  if [[ -e "$quadlet_path" ]]; then
    log "removing legacy Quadlet source $quadlet_path"
    rm -f "$quadlet_path"
    ok "removed $quadlet_path"
    LEGACY_UNIT_FILES_CHANGED=1
  else
    skip "legacy Quadlet source $quadlet_path already absent"
  fi
}

stop_disable_legacy_quadlet_unit() {
  local unit_name="$1"

  if ! service_exists "$unit_name"; then
    skip "$unit_name not installed"
    return 0
  fi

  if service_active "$unit_name"; then
    log "stopping legacy $unit_name"
    systemctl stop "$unit_name" >/dev/null 2>&1 || true
    ok "stopped $unit_name"
  else
    skip "$unit_name already stopped"
  fi

  if service_enabled "$unit_name"; then
    log "disabling legacy $unit_name"
    systemctl disable "$unit_name" >/dev/null 2>&1 || true
    ok "disabled $unit_name"
  else
    skip "$unit_name already disabled"
  fi
}

remove_legacy_container_if_present() {
  local container_name="$1"

  if podman container exists "$container_name" 2>/dev/null; then
    log "removing legacy container $container_name"
    podman rm -f "$container_name" >/dev/null 2>&1 || true
    ok "removed legacy container $container_name"
  else
    skip "legacy container $container_name already absent"
  fi
}

cleanup_legacy_quadlet_stack() {
  stop_disable_legacy_quadlet_unit gluetun.service
  stop_disable_legacy_quadlet_unit bbc-chromium.service
  stop_disable_legacy_quadlet_unit resolver.service

  remove_legacy_quadlet_source "$LEGACY_QUADLET_GLUETUN_PATH"
  remove_legacy_quadlet_source "$LEGACY_QUADLET_BBC_CHROMIUM_PATH"
  remove_legacy_quadlet_source "$LEGACY_QUADLET_RESOLVER_PATH"

  remove_legacy_container_if_present gluetun
  remove_legacy_container_if_present bbc-chromium
  remove_legacy_container_if_present resolver
}

ensure_bbc_netns_unit() {
  local write_changed

  write_if_different "$BBC_NETNS_UNIT_PATH" 644 <<EOF
[Unit]
Description=Radiobox helper to bind bbc netns to the live Gluetun container
After=radiobox-gluetun.service
Requires=radiobox-gluetun.service
BindsTo=radiobox-gluetun.service
PartOf=radiobox-gluetun.service

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=${BBC_NETNS_BIND_HELPER_PATH}
ExecStop=/bin/bash -lc 'umount /var/run/netns/bbc 2>/dev/null || umount -l /var/run/netns/bbc 2>/dev/null || true; rm -f /var/run/netns/bbc'

[Install]
WantedBy=multi-user.target
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing radiobox-bbc-netns.service"
    ok "updated $BBC_NETNS_UNIT_PATH"
    BBC_NETNS_UNIT_CHANGED=1
  else
    skip "radiobox-bbc-netns.service already current"
    BBC_NETNS_UNIT_CHANGED=0
  fi
}

ensure_bbc_socks_helper() {
  local write_changed

  write_if_different "$BBC_SOCKS_HELPER_PATH" 755 <<EOF
#!/usr/bin/env bash
set -euo pipefail
exec ip netns exec bbc microsocks -i 127.0.0.1 -p ${BBC_SOCKS_PORT}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing bbc SOCKS helper"
    ok "updated $BBC_SOCKS_HELPER_PATH"
    BBC_SOCKS_HELPER_CHANGED=1
  else
    skip "bbc SOCKS helper already current"
    BBC_SOCKS_HELPER_CHANGED=0
  fi
}

ensure_bbc_socks_unit() {
  local write_changed

  write_if_different "$BBC_SOCKS_UNIT_PATH" 644 <<EOF
[Unit]
Description=Radiobox bbc netns SOCKS5 proxy
After=radiobox-bbc-netns.service
Requires=radiobox-bbc-netns.service
BindsTo=radiobox-bbc-netns.service
PartOf=radiobox-bbc-netns.service

[Service]
Type=simple
ExecStart=/bin/bash -lc 'exec ip netns exec bbc microsocks -i 127.0.0.1 -p ${BBC_SOCKS_PORT}'
Restart=always
RestartSec=2

[Install]
WantedBy=multi-user.target
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing radiobox-bbc-socks.service"
    ok "updated $BBC_SOCKS_UNIT_PATH"
    BBC_SOCKS_UNIT_CHANGED=1
  else
    skip "radiobox-bbc-socks.service already current"
    BBC_SOCKS_UNIT_CHANGED=0
  fi
}

ensure_bbc_socks_relay_helper() {
  local write_changed

  write_if_different "$BBC_SOCKS_RELAY_HELPER_PATH" 755 <<EOF
#!/usr/bin/env bash
set -euo pipefail
exec ip netns exec bbc socat STDIO TCP:127.0.0.1:${BBC_SOCKS_PORT}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing bbc SOCKS relay helper"
    ok "updated $BBC_SOCKS_RELAY_HELPER_PATH"
    BBC_SOCKS_RELAY_HELPER_CHANGED=1
  else
    skip "bbc SOCKS relay helper already current"
    BBC_SOCKS_RELAY_HELPER_CHANGED=0
  fi
}

ensure_bbc_socks_relay_unit() {
  local write_changed

  write_if_different "$BBC_SOCKS_RELAY_UNIT_PATH" 644 <<EOF
[Unit]
Description=Radiobox root-netns relay to bbc SOCKS proxy
After=radiobox-bbc-socks.service
Requires=radiobox-bbc-socks.service
BindsTo=radiobox-bbc-socks.service
PartOf=radiobox-bbc-socks.service

[Service]
Type=simple
ExecStart=/usr/bin/socat TCP-LISTEN:${BBC_SOCKS_PORT},bind=127.0.0.1,reuseaddr,fork EXEC:${BBC_SOCKS_RELAY_HELPER_PATH}
Restart=always
RestartSec=2

[Install]
WantedBy=multi-user.target
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing radiobox-bbc-socks-relay.service"
    ok "updated $BBC_SOCKS_RELAY_UNIT_PATH"
    BBC_SOCKS_RELAY_UNIT_CHANGED=1
  else
    skip "radiobox-bbc-socks-relay.service already current"
    BBC_SOCKS_RELAY_UNIT_CHANGED=0
  fi
}

ensure_bbc_cdp_relay_helper() {
  local write_changed

  write_if_different "$BBC_CDP_RELAY_HELPER_PATH" 755 <<EOF
#!/usr/bin/env bash
set -euo pipefail
exec ip netns exec bbc socat STDIO TCP:127.0.0.1:${BBC_CDP_PORT}
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing bbc CDP relay helper"
    ok "updated $BBC_CDP_RELAY_HELPER_PATH"
    BBC_CDP_RELAY_HELPER_CHANGED=1
  else
    skip "bbc CDP relay helper already current"
    BBC_CDP_RELAY_HELPER_CHANGED=0
  fi
}

ensure_bbc_cdp_relay_unit() {
  local write_changed

  write_if_different "$BBC_CDP_RELAY_UNIT_PATH" 644 <<EOF
[Unit]
Description=Radiobox root-netns relay to bbc CDP endpoint
After=radiobox-bbc-netns.service radiobox-bbc-chromium.service
Requires=radiobox-bbc-netns.service radiobox-bbc-chromium.service
BindsTo=radiobox-bbc-netns.service radiobox-bbc-chromium.service
PartOf=radiobox-bbc-netns.service radiobox-bbc-chromium.service

[Service]
Type=simple
ExecStart=/usr/bin/socat TCP-LISTEN:${BBC_CDP_PORT},bind=127.0.0.1,reuseaddr,fork EXEC:${BBC_CDP_RELAY_HELPER_PATH}
Restart=always
RestartSec=2

[Install]
WantedBy=multi-user.target
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing radiobox-bbc-cdp-relay.service"
    ok "updated $BBC_CDP_RELAY_UNIT_PATH"
    BBC_CDP_RELAY_UNIT_CHANGED=1
  else
    skip "radiobox-bbc-cdp-relay.service already current"
    BBC_CDP_RELAY_UNIT_CHANGED=0
  fi
}

reload_systemd_if_needed() {
  if [[ "$GLUETUN_UNIT_CHANGED" == "1" || "$BBC_CHROMIUM_UNIT_CHANGED" == "1" || "$RESOLVER_QUADLET_CHANGED" == "1" || "$ORCHESTRATOR_QUADLET_CHANGED" == "1" || "$PIPER_QUADLET_CHANGED" == "1" || "$WAKEWORD_QUADLET_CHANGED" == "1" || "$BBC_NETNS_UNIT_CHANGED" == "1" || "$BBC_SOCKS_UNIT_CHANGED" == "1" || "$BBC_SOCKS_RELAY_UNIT_CHANGED" == "1" || "$BBC_CDP_RELAY_UNIT_CHANGED" == "1" || "$LEGACY_UNIT_FILES_CHANGED" == "1" ]]; then
    log "reloading systemd units"
    systemctl daemon-reload
    ok "reloaded systemd units"
  else
    skip "systemd daemon reload not needed"
  fi
}

bbc_socks_active() {
  service_active radiobox-bbc-socks.service || return 1
  ip netns exec bbc bash -lc "ss -ltn '( sport = :${BBC_SOCKS_PORT} )' | grep -q 127.0.0.1:${BBC_SOCKS_PORT}"
}

root_socks_relay_active() {
  service_active radiobox-bbc-socks-relay.service || return 1
  bash -lc "ss -ltn '( sport = :${BBC_SOCKS_PORT} )' | grep -q 127.0.0.1:${BBC_SOCKS_PORT}"
}

bbc_cdp_relay_active() {
  service_active radiobox-bbc-cdp-relay.service || return 1
  bash -lc "ss -ltn '( sport = :${BBC_CDP_PORT} )' | grep -q 127.0.0.1:${BBC_CDP_PORT}"
}

gluetun_ready() {
  service_active radiobox-gluetun.service || return 1
  podman logs ${GLUETUN_CONTAINER_NAME} 2>&1 | grep -qF '[ip getter] Public IP address is'
}

chromium_cdp_ready() {
  service_active radiobox-bbc-chromium.service || return 1
  ip netns exec bbc curl -fsS --max-time 5 http://127.0.0.1:9222/json/version | grep -q 'webSocketDebuggerUrl'
}

resolver_ready() {
  service_active radiobox-resolver.service || return 1
  curl -fsS --max-time 5 http://127.0.0.1:3000/health 2>/dev/null | python3 -c "import json,sys; d=json.load(sys.stdin); assert isinstance(d.get('resolver',{}).get('running'), bool)"
}

wait_for_gluetun_ready() {
  local attempt

  for attempt in $(seq 1 60); do
    if gluetun_ready; then
      return 0
    fi

    if ! service_active radiobox-gluetun.service; then
      systemctl status --no-pager radiobox-gluetun.service >&2 || true
      podman logs ${GLUETUN_CONTAINER_NAME} >&2 || true
      die "radiobox-gluetun.service is not active"
    fi

    sleep 2
  done

  podman logs ${GLUETUN_CONTAINER_NAME} >&2 || true
  die "timed out waiting for Gluetun to confirm public IP through tunnel"
}

bbc_netns_bound_to_live_container() {
  local container_pid
  local bind_inode
  local target_inode

  [[ -e /var/run/netns/bbc ]] || return 1

  container_pid="$(podman inspect -f '{{.State.Pid}}' ${GLUETUN_CONTAINER_NAME} 2>/dev/null || true)"
  [[ -n "$container_pid" && "$container_pid" != "0" ]] || return 1

  bind_inode="$(stat -Lc '%i' /var/run/netns/bbc 2>/dev/null || true)"
  target_inode="$(stat -Lc '%i' "/proc/${container_pid}/ns/net" 2>/dev/null || true)"

  [[ -n "$bind_inode" && "$bind_inode" == "$target_inode" ]]
}

ensure_gluetun_running() {
  if [[ "$GLUETUN_ENV_CHANGED" == "0" && "$GLUETUN_UNIT_CHANGED" == "0" ]] && service_active radiobox-gluetun.service; then
    skip "gluetun already running"
    return 0
  fi

  stop_legacy_resolver_for_cdp_cutover
  systemctl reset-failed radiobox-gluetun.service radiobox-bbc-netns.service radiobox-bbc-chromium.service >/dev/null 2>&1 || true

  if service_active radiobox-gluetun.service; then
    log "restarting gluetun"
    systemctl restart radiobox-gluetun.service
  else
    log "starting gluetun"
    systemctl start radiobox-gluetun.service
  fi

  wait_for_gluetun_ready
  ok "gluetun confirmed public IP through tunnel"
}

ensure_bbc_netns_binding() {
  if ! service_enabled radiobox-bbc-netns.service; then
    log "enabling radiobox-bbc-netns.service"
    systemctl enable radiobox-bbc-netns.service >/dev/null
    ok "enabled radiobox-bbc-netns.service"
  else
    skip "radiobox-bbc-netns.service already enabled"
  fi

  if [[ "$BBC_NETNS_UNIT_CHANGED" == "0" ]] && service_active radiobox-bbc-netns.service && bbc_netns_bound_to_live_container; then
    skip "bbc netns already bound to the live gluetun container"
    return 0
  fi

  if service_active radiobox-bbc-socks-relay.service; then
    log "stopping root SOCKS relay before rebinding bbc netns"
    systemctl stop radiobox-bbc-socks-relay.service
    ok "stopped root SOCKS relay"
  fi

  if service_active radiobox-bbc-cdp-relay.service; then
    log "stopping root CDP relay before rebinding bbc netns"
    systemctl stop radiobox-bbc-cdp-relay.service
    ok "stopped root CDP relay"
  fi

  if service_active radiobox-bbc-socks.service; then
    log "stopping bbc SOCKS proxy before rebinding bbc netns"
    systemctl stop radiobox-bbc-socks.service
    ok "stopped bbc SOCKS proxy"
  fi

  log "binding bbc netns to gluetun"
  systemctl restart radiobox-bbc-netns.service

  if ! bbc_netns_bound_to_live_container; then
    die "bbc netns is not bound to the live gluetun container"
  fi

  ok "bbc netns bound to the live gluetun container"
}

ensure_bbc_socks_bridge() {
  if ! service_enabled radiobox-bbc-socks.service; then
    log "enabling radiobox-bbc-socks.service"
    systemctl enable radiobox-bbc-socks.service >/dev/null
    ok "enabled radiobox-bbc-socks.service"
  else
    skip "radiobox-bbc-socks.service already enabled"
  fi

  if [[ "$BBC_SOCKS_UNIT_CHANGED" == "0" ]] && bbc_socks_active; then
    skip "bbc SOCKS proxy already running"
  else
    log "starting bbc SOCKS proxy"
    systemctl restart radiobox-bbc-socks.service
    bbc_socks_active || die "bbc SOCKS proxy did not start on 127.0.0.1:${BBC_SOCKS_PORT}"
    ok "bbc SOCKS proxy is listening inside bbc"
  fi

  if ! service_enabled radiobox-bbc-socks-relay.service; then
    log "enabling radiobox-bbc-socks-relay.service"
    systemctl enable radiobox-bbc-socks-relay.service >/dev/null
    ok "enabled radiobox-bbc-socks-relay.service"
  else
    skip "radiobox-bbc-socks-relay.service already enabled"
  fi

  if [[ "$BBC_SOCKS_RELAY_UNIT_CHANGED" == "0" && "$BBC_SOCKS_HELPER_CHANGED" == "0" ]] && root_socks_relay_active; then
    skip "root SOCKS relay already running"
  else
    log "starting root SOCKS relay"
    systemctl restart radiobox-bbc-socks-relay.service
    root_socks_relay_active || die "root SOCKS relay did not start on 127.0.0.1:${BBC_SOCKS_PORT}"
    ok "root SOCKS relay is listening on 127.0.0.1:${BBC_SOCKS_PORT}"
  fi
}

ensure_bbc_cdp_relay() {
  if ! service_enabled radiobox-bbc-cdp-relay.service; then
    log "enabling radiobox-bbc-cdp-relay.service"
    systemctl enable radiobox-bbc-cdp-relay.service >/dev/null
    ok "enabled radiobox-bbc-cdp-relay.service"
  else
    skip "radiobox-bbc-cdp-relay.service already enabled"
  fi

  if [[ "$BBC_CDP_RELAY_UNIT_CHANGED" == "0" && "$BBC_CDP_RELAY_HELPER_CHANGED" == "0" ]] && bbc_cdp_relay_active; then
    skip "root CDP relay already running"
  else
    log "starting root CDP relay"
    systemctl restart radiobox-bbc-cdp-relay.service
    bbc_cdp_relay_active || die "root CDP relay did not start on 127.0.0.1:${BBC_CDP_PORT}"
    ok "root CDP relay is listening on 127.0.0.1:${BBC_CDP_PORT}"
  fi
}

ensure_bbc_chromium_running() {
  if [[ "$BBC_CHROMIUM_UNIT_CHANGED" == "0" ]] && chromium_cdp_ready; then
    skip "Chromium container already running"
    return 0
  fi

  log "starting Chromium container in bbc"
  systemctl reset-failed radiobox-bbc-chromium.service >/dev/null 2>&1 || true
  systemctl restart radiobox-bbc-chromium.service

  for _ in $(seq 1 30); do
    if chromium_cdp_ready; then
      ok "Chromium container is serving CDP inside bbc netns on 127.0.0.1:9222"
      return 0
    fi
    sleep 1
  done

  journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager >&2 || true
  podman logs ${BBC_CHROMIUM_CONTAINER_NAME} >&2 || true
  die "radiobox-bbc-chromium.service did not make CDP reachable inside bbc netns on 127.0.0.1:9222"
}

ensure_resolver_running() {
  if [[ "$RESOLVER_QUADLET_CHANGED" == "0" && "$RESOLVER_ENV_CHANGED" == "0" ]] && resolver_ready; then
    skip "resolver container already running"
    return 0
  fi

  log "starting resolver container"
  systemctl reset-failed radiobox-resolver.service >/dev/null 2>&1 || true
  systemctl restart radiobox-resolver.service

  for _ in $(seq 1 30); do
    if resolver_ready; then
      ok "resolver is serving /health on 127.0.0.1:3000"
      return 0
    fi
    sleep 1
  done

  journalctl -u radiobox-resolver.service -n 50 --no-pager >&2 || true
  podman logs ${RESOLVER_CONTAINER_NAME} >&2 || true
  return 1
}

restore_legacy_radiobox_resolver_if_available() {
  if ! service_exists "$LEGACY_RADIOBOX_RESOLVER_UNIT"; then
    return 0
  fi

  if service_active "$LEGACY_RADIOBOX_RESOLVER_UNIT"; then
    skip "legacy ${LEGACY_RADIOBOX_RESOLVER_UNIT} already active"
    return 0
  fi

  log "resolver health failed; restoring legacy ${LEGACY_RADIOBOX_RESOLVER_UNIT}"
  systemctl reset-failed "$LEGACY_RADIOBOX_RESOLVER_UNIT" >/dev/null 2>&1 || true
  if systemctl start "$LEGACY_RADIOBOX_RESOLVER_UNIT" >/dev/null 2>&1; then
    ok "restored legacy ${LEGACY_RADIOBOX_RESOLVER_UNIT}"
  else
    skip "legacy ${LEGACY_RADIOBOX_RESOLVER_UNIT} could not be restarted"
  fi
}

cleanup_legacy_radiobox_resolver() {
  stop_disable_legacy_quadlet_unit "$LEGACY_RADIOBOX_RESOLVER_UNIT"
  remove_legacy_quadlet_source "$LEGACY_RADIOBOX_RESOLVER_QUADLET_PATH"

  if [[ -f "$LEGACY_RADIOBOX_RESOLVER_ENV_PATH" ]]; then
    log "removing legacy env file $LEGACY_RADIOBOX_RESOLVER_ENV_PATH"
    rm -f "$LEGACY_RADIOBOX_RESOLVER_ENV_PATH"
    ok "removed $LEGACY_RADIOBOX_RESOLVER_ENV_PATH"
  else
    skip "legacy env file $LEGACY_RADIOBOX_RESOLVER_ENV_PATH already absent"
  fi

  skip "legacy radiobox-resolver container cleanup skipped; radiobox-resolver is now the canonical Quadlet container name"

  if run_remote_image_rm="$(podman image ls --format '{{.Repository}}:{{.Tag}}' | grep "^${LEGACY_RADIOBOX_RESOLVER_IMAGE_PREFIX}" || true)"; [[ -n "$run_remote_image_rm" ]]; then
    log "removing legacy radiobox-resolver images"
    while IFS= read -r image_ref; do
      [[ -n "$image_ref" ]] || continue
      podman image rm "$image_ref" >/dev/null 2>&1 || true
    done <<< "$run_remote_image_rm"
    ok "removed legacy radiobox-resolver image tags"
  else
    skip "legacy radiobox-resolver images already absent"
  fi
}

snapshot_nord_state() {
  local unit

  if [[ -f "$NORD_STATE_SNAPSHOT" ]]; then
    skip "NordVPN pre-slice snapshot already exists"
    return 0
  fi

  log "capturing pre-slice NordVPN service state"
  install -d -m 755 /var/lib/radiobox

  {
    echo "timestamp=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    for unit in nordlynxd.service nordvpnd.service nordvpn.service; do
      echo "[$unit]"
      if service_exists "$unit"; then
        echo "enabled=$(systemctl is-enabled "$unit" 2>/dev/null || true)"
        echo "active=$(systemctl is-active "$unit" 2>/dev/null || true)"
      else
        echo "missing=yes"
      fi
      echo
    done
  } > "$NORD_STATE_SNAPSHOT"

  ok "captured pre-slice NordVPN state"
}

disable_nord_services() {
  local unit
  local mutated=0

  # nordvpnd installs iptables kill-switch rules and may rewrite
  # /etc/resolv.conf at startup. systemctl stop/disable does not undo
  # either, so without an explicit teardown apt traffic stays blocked
  # after the daemon goes away. Clear client state via the CLI first.
  if command -v nordvpn >/dev/null 2>&1 && service_active nordvpnd.service; then
    log "clearing NordVPN client state before disable"
    nordvpn set killswitch off >/dev/null 2>&1 || true
    nordvpn disconnect >/dev/null 2>&1 || true
  fi

  for unit in nordlynxd.service nordvpnd.service nordvpn.service; do
    if ! service_exists "$unit"; then
      skip "$unit not installed"
      continue
    fi

    if service_active "$unit"; then
      log "disabling $unit"
      systemctl disable --now "$unit" >/dev/null 2>&1 || true
      ok "disabled $unit"
      mutated=1
    elif service_enabled "$unit"; then
      log "disabling $unit"
      systemctl disable "$unit" >/dev/null 2>&1 || true
      ok "disabled $unit"
      mutated=1
    else
      skip "$unit already disabled"
    fi
  done

  if [[ "$mutated" == "1" ]] && systemctl is-active --quiet systemd-resolved 2>/dev/null; then
    systemctl restart systemd-resolved >/dev/null 2>&1 || true
  fi

  if [[ "$mutated" == "0" ]]; then
    skip "root NordVPN services already disabled"
  fi
}

assert_root_default_route() {
  local before="$1"
  local after

  after="$(snapshot_default_route)"

  if [[ "$after" != "$before" ]]; then
    die "root default route changed unexpectedly (before: '$before', after: '$after')"
  fi

  if route_uses_vpn_interface "$after"; then
    die "root default route now uses a VPN interface: '$after'"
  fi

  ok "root default route unchanged"
}

main() {
  local root_default_route_before

  assert_root
  require_commands
  load_operator_env
  detect_orchestrator_audio_backend

  install -d -m 755 /etc/radiobox
  install -d -m 755 "$QUADLET_DEST_DIR"
  install -d -m 755 /usr/local/lib/radiobox-bbc-netns

  root_default_route_before="$(snapshot_default_route)"
  [[ -n "$root_default_route_before" ]] || die "could not determine root default route before provisioning"

  snapshot_nord_state
  disable_nord_services
  ensure_podman
  ensure_bridge_packages
  ensure_gluetun_image
  ensure_chromium_image_present
  ensure_resolver_image_present
  ensure_orchestrator_image_present
  ensure_piper_image_present
  ensure_wakeword_image_present
  ensure_gluetun_env_file
  ensure_resolver_env_file
  ensure_orchestrator_env_file
  ensure_piper_env_file
  ensure_wakeword_env_file
  ensure_resolver_storage_state_file
  ensure_bbc_netns_mountpoint
  ensure_bbc_netns_bind_helper
  ensure_gluetun_quadlet
  ensure_bbc_chromium_quadlet
  ensure_resolver_quadlet
  ensure_orchestrator_quadlet
  ensure_piper_quadlet
  ensure_wakeword_quadlet
  ensure_wakeword_fixture
  LEGACY_UNIT_FILES_CHANGED=0
  remove_legacy_service_unit "$LEGACY_GLUETUN_UNIT_PATH"
  remove_legacy_service_unit "$LEGACY_BBC_CHROMIUM_UNIT_PATH"
  remove_legacy_service_unit "$LEGACY_RESOLVER_UNIT_PATH"
  cleanup_legacy_quadlet_stack
  ensure_bbc_netns_unit
  ensure_bbc_socks_helper
  ensure_bbc_socks_unit
  ensure_bbc_socks_relay_helper
  ensure_bbc_socks_relay_unit
  ensure_bbc_cdp_relay_helper
  ensure_bbc_cdp_relay_unit
  reload_systemd_if_needed
  ensure_gluetun_running
  ensure_bbc_netns_binding
  ensure_bbc_chromium_running
  ensure_bbc_cdp_relay
  ensure_bbc_socks_bridge
  if ! ensure_resolver_running; then
    restore_legacy_radiobox_resolver_if_available
    die "radiobox-resolver.service did not make /health reachable on 127.0.0.1:3000; leaving legacy resolver in place"
  fi
  cleanup_legacy_radiobox_resolver
  ensure_piper_running
  ensure_wakeword_running
  ensure_orchestrator_running
  assert_root_default_route "$root_default_route_before"

  ok "guest provisioning complete"
}

main "$@"
