#!/usr/bin/env bash

set -euo pipefail

GLUETUN_TAG="${GLUETUN_TAG:-v3.41.1}"
GLUETUN_PRIMARY_IMAGE="ghcr.io/qdm12/gluetun:${GLUETUN_TAG}"
GLUETUN_FALLBACK_IMAGE="docker.io/qmcgaw/gluetun:${GLUETUN_TAG}"
GLUETUN_LOCAL_IMAGE="localhost/radiobox-gluetun:${GLUETUN_TAG}"
CHROMIUM_IMAGE_REPOSITORY="localhost/radiobox-bbc-chromium"
GLUETUN_SOURCE_ENV="${1:-/tmp/radiobox-gluetun.env}"
GLUETUN_ENV_PATH="/etc/radiobox/gluetun.env"
GLUETUN_CONTAINER_NAME="gluetun"
GLUETUN_UNIT_PATH="/etc/systemd/system/radiobox-gluetun.service"
BBC_CHROMIUM_CONTAINER_NAME="radiobox-bbc-chromium"
BBC_CHROMIUM_UNIT_PATH="/etc/systemd/system/radiobox-bbc-chromium.service"
BBC_NETNS_UNIT_PATH="/etc/systemd/system/radiobox-bbc-netns.service"
BBC_NETNS_BIND_HELPER_PATH="/usr/local/lib/radiobox-bbc-netns/bind-bbc-netns.sh"
BBC_SOCKS_HELPER_PATH="/usr/local/lib/radiobox-bbc-netns/bbc-socks.sh"
BBC_SOCKS_UNIT_PATH="/etc/systemd/system/radiobox-bbc-socks.service"
BBC_SOCKS_PORT="${BBC_SOCKS_PORT:-1080}"
BBC_SOCKS_RELAY_HELPER_PATH="/usr/local/lib/radiobox-bbc-netns/bbc-socks-relay.sh"
BBC_SOCKS_RELAY_UNIT_PATH="/etc/systemd/system/radiobox-bbc-socks-relay.service"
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

stop_legacy_vm_service_for_cdp_cutover() {
  local cdp_pids

  if service_exists vm-service.service && service_active vm-service.service; then
    log "stopping vm-service before publishing CDP through Gluetun"
    systemctl stop vm-service.service
    ok "stopped vm-service.service"
  else
    skip "vm-service.service already stopped"
  fi

  cdp_pids="$(ss -ltnp '( sport = :9222 )' 2>/dev/null | awk -F 'pid=' '/pid=/{split($2,a,/,|\)/); print a[1]}' | sort -u)"
  if [[ -n "$cdp_pids" ]]; then
    log "clearing existing CDP listeners on 127.0.0.1:9222"
    while IFS= read -r pid; do
      [[ -n "$pid" ]] || continue
      kill -9 "$pid" 2>/dev/null || true
    done <<< "$cdp_pids"
    ok "cleared existing CDP listeners"
  else
    skip "no existing CDP listeners on 127.0.0.1:9222"
  fi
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
  CHROMIUM_IMAGE_TAG="${CHROMIUM_IMAGE_TAG:-debian-trixie-$(date +%Y%m%d)}"
  CHROMIUM_IMAGE_REF="${CHROMIUM_IMAGE_REPOSITORY}:${CHROMIUM_IMAGE_TAG}"

  if [[ "$GLUETUN_FIREWALL" != "on" ]]; then
    die "GLUETUN_FIREWALL must be 'on' for the bbc netns kill-switch"
  fi
}

ensure_chromium_image_present() {
  if podman image exists "$CHROMIUM_IMAGE_REF"; then
    skip "Chromium image already present ($CHROMIUM_IMAGE_REF)"
    return 0
  fi

  die "Chromium image not present on the guest: $CHROMIUM_IMAGE_REF. Run deploy/satellite/build-and-push-chromium.sh first."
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

ensure_bbc_netns_bind_helper() {
  local write_changed

  write_if_different "$BBC_NETNS_BIND_HELPER_PATH" 755 <<'EOF'
#!/usr/bin/env bash
set -euo pipefail

container_pid=""
target_inode=""

for _ in $(seq 1 20); do
  container_pid="$(podman inspect -f '{{.State.Pid}}' gluetun 2>/dev/null || true)"

  if [[ -n "$container_pid" && "$container_pid" != "0" && -e "/proc/${container_pid}/ns/net" ]]; then
    target_inode="$(stat -Lc '%i' "/proc/${container_pid}/ns/net" 2>/dev/null || true)"
    if [[ -n "$target_inode" ]]; then
      break
    fi
  fi

  sleep 0.5
done

if [[ -z "$container_pid" || "$container_pid" == "0" || -z "$target_inode" ]]; then
  echo "gluetun replacement container did not expose a live network namespace within 10s" >&2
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

echo "bbc netns did not rebind to gluetun pid ${container_pid} within 10s" >&2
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

ensure_gluetun_unit() {
  local write_changed

  write_if_different "$GLUETUN_UNIT_PATH" 644 <<EOF
[Unit]
Description=Radiobox Gluetun VPN for bbc network slice
Wants=network-online.target
After=network-online.target

[Service]
Type=simple
Restart=always
RestartSec=5
EnvironmentFile=${GLUETUN_ENV_PATH}
ExecStartPre=-/usr/bin/podman rm -f ${BBC_CHROMIUM_CONTAINER_NAME}
ExecStartPre=-/usr/bin/podman rm -f ${GLUETUN_CONTAINER_NAME}
ExecStart=/usr/bin/podman run \
  --name ${GLUETUN_CONTAINER_NAME} \
  --rm \
  --replace \
  -p 127.0.0.1:9222:9222 \
  --cap-add=NET_ADMIN \
  --device=/dev/net/tun \
  --env-file ${GLUETUN_ENV_PATH} \
  --network bridge \
  --pull=never \
  ${GLUETUN_LOCAL_IMAGE}
ExecStop=/usr/bin/podman stop -t 10 ${GLUETUN_CONTAINER_NAME}

[Install]
WantedBy=multi-user.target
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing radiobox-gluetun.service"
    ok "updated $GLUETUN_UNIT_PATH"
    GLUETUN_UNIT_CHANGED=1
  else
    skip "radiobox-gluetun.service already current"
    GLUETUN_UNIT_CHANGED=0
  fi
}

ensure_bbc_chromium_unit() {
  local write_changed

  write_if_different "$BBC_CHROMIUM_UNIT_PATH" 644 <<EOF
[Unit]
Description=Radiobox Chromium in bbc netns
Wants=network-online.target
After=radiobox-gluetun.service
Requires=radiobox-gluetun.service
BindsTo=radiobox-gluetun.service
PartOf=radiobox-gluetun.service
StartLimitIntervalSec=300
StartLimitBurst=10

[Service]
Type=simple
Restart=on-failure
RestartSec=5s
KillSignal=SIGTERM
TimeoutStopSec=10s
ExecStartPre=-/usr/bin/podman rm -f ${BBC_CHROMIUM_CONTAINER_NAME}
ExecStart=/usr/bin/podman run --rm --replace --name ${BBC_CHROMIUM_CONTAINER_NAME} --network=container:${GLUETUN_CONTAINER_NAME} --mount type=tmpfs,destination=/data --pull=never ${CHROMIUM_IMAGE_REF}
ExecStop=/usr/bin/podman stop -t 10 ${BBC_CHROMIUM_CONTAINER_NAME}

[Install]
WantedBy=multi-user.target
EOF
  write_changed="$WRITE_CHANGED"

  if [[ "$write_changed" == "1" ]]; then
    log "writing radiobox-bbc-chromium.service"
    ok "updated $BBC_CHROMIUM_UNIT_PATH"
    BBC_CHROMIUM_UNIT_CHANGED=1
  else
    skip "radiobox-bbc-chromium.service already current"
    BBC_CHROMIUM_UNIT_CHANGED=0
  fi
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

reload_systemd_if_needed() {
  if [[ "$GLUETUN_UNIT_CHANGED" == "1" || "$BBC_CHROMIUM_UNIT_CHANGED" == "1" || "$BBC_NETNS_UNIT_CHANGED" == "1" || "$BBC_SOCKS_UNIT_CHANGED" == "1" || "$BBC_SOCKS_RELAY_UNIT_CHANGED" == "1" ]]; then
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

gluetun_ready() {
  service_active radiobox-gluetun.service || return 1
  podman logs gluetun 2>&1 | grep -qF '[ip getter] Public IP address is'
}

chromium_cdp_ready() {
  service_active radiobox-bbc-chromium.service || return 1
  curl -sf http://127.0.0.1:9222/json/version | grep -q 'webSocketDebuggerUrl'
}

wait_for_gluetun_ready() {
  local attempt

  for attempt in $(seq 1 60); do
    if gluetun_ready; then
      return 0
    fi

    if ! service_active radiobox-gluetun.service; then
      systemctl status --no-pager radiobox-gluetun.service >&2 || true
      podman logs gluetun >&2 || true
      die "radiobox-gluetun.service is not active"
    fi

    sleep 2
  done

  podman logs gluetun >&2 || true
  die "timed out waiting for Gluetun to confirm public IP through tunnel"
}

bbc_netns_bound_to_live_container() {
  local container_pid
  local bind_inode
  local target_inode

  [[ -e /var/run/netns/bbc ]] || return 1

  container_pid="$(podman inspect -f '{{.State.Pid}}' gluetun 2>/dev/null || true)"
  [[ -n "$container_pid" && "$container_pid" != "0" ]] || return 1

  bind_inode="$(stat -Lc '%i' /var/run/netns/bbc 2>/dev/null || true)"
  target_inode="$(stat -Lc '%i' "/proc/${container_pid}/ns/net" 2>/dev/null || true)"

  [[ -n "$bind_inode" && "$bind_inode" == "$target_inode" ]]
}

ensure_gluetun_running() {
  if ! service_enabled radiobox-gluetun.service; then
    log "enabling radiobox-gluetun.service"
    systemctl enable radiobox-gluetun.service >/dev/null
    ok "enabled radiobox-gluetun.service"
  else
    skip "radiobox-gluetun.service already enabled"
  fi

  if [[ "$GLUETUN_ENV_CHANGED" == "0" && "$GLUETUN_UNIT_CHANGED" == "0" ]] && gluetun_ready; then
    skip "gluetun already running"
    return 0
  fi

  stop_legacy_vm_service_for_cdp_cutover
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

ensure_bbc_chromium_running() {
  if ! service_enabled radiobox-bbc-chromium.service; then
    log "enabling radiobox-bbc-chromium.service"
    systemctl enable radiobox-bbc-chromium.service >/dev/null
    ok "enabled radiobox-bbc-chromium.service"
  else
    skip "radiobox-bbc-chromium.service already enabled"
  fi

  if [[ "$BBC_CHROMIUM_UNIT_CHANGED" == "0" ]] && chromium_cdp_ready; then
    skip "Chromium container already running"
    return 0
  fi

  log "starting Chromium container in bbc"
  systemctl reset-failed radiobox-bbc-chromium.service >/dev/null 2>&1 || true
  systemctl restart radiobox-bbc-chromium.service

  for _ in $(seq 1 30); do
    if chromium_cdp_ready; then
      ok "Chromium container is serving CDP on 127.0.0.1:9222"
      return 0
    fi
    sleep 1
  done

  journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager >&2 || true
  podman logs ${BBC_CHROMIUM_CONTAINER_NAME} >&2 || true
  die "radiobox-bbc-chromium.service did not make CDP reachable on 127.0.0.1:9222"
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

  install -d -m 755 /etc/radiobox
  install -d -m 755 /usr/local/lib/radiobox-bbc-netns

  root_default_route_before="$(snapshot_default_route)"
  [[ -n "$root_default_route_before" ]] || die "could not determine root default route before provisioning"

  snapshot_nord_state
  disable_nord_services
  ensure_podman
  ensure_bridge_packages
  ensure_gluetun_image
  ensure_chromium_image_present
  ensure_gluetun_env_file
  ensure_bbc_netns_bind_helper
  ensure_gluetun_unit
  ensure_bbc_chromium_unit
  ensure_bbc_netns_unit
  ensure_bbc_socks_helper
  ensure_bbc_socks_unit
  ensure_bbc_socks_relay_helper
  ensure_bbc_socks_relay_unit
  reload_systemd_if_needed
  ensure_gluetun_running
  ensure_bbc_netns_binding
  ensure_bbc_chromium_running
  ensure_bbc_socks_bridge
  assert_root_default_route "$root_default_route_before"

  ok "guest provisioning complete"
}

main "$@"
