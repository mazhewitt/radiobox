#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ENV_FILE="$REPO_ROOT/vm-service/.env"

source "$REPO_ROOT/deploy/lib/remote.sh"

failures=0
PRIMARY_COUNTRY_ENDPOINT="https://ifconfig.co/country-iso"
FALLBACK_COUNTRY_ENDPOINT="https://ipinfo.io/country"
CHROMIUM_LOG_HINT="For Chromium-specific failures inspect 'journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager' and 'podman logs radiobox-bbc-chromium'."
GLUETUN_WARMUP_WINDOW_SECONDS=60
GLUETUN_WARMUP_BACKOFF_SECONDS=5

load_vm_target() {
  VM_PROVIDER="$(read_env_value "$ENV_FILE" VM_PROVIDER || true)"
  VM_INSTANCE_NAME="$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)"
  VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
  VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
  VM_DEPLOY_PATH="$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)"

  resolve_vm_provider
}

probe_pass() {
  printf 'PASS %s\n' "$1"
}

probe_fail() {
  printf 'FAIL %s\n' "$1"
  failures=$((failures + 1))
}

fetch_country_code() {
  local command_prefix="$1"
  local endpoint
  local country_code

  for endpoint in "$PRIMARY_COUNTRY_ENDPOINT" "$FALLBACK_COUNTRY_ENDPOINT"; do
    if country_code="$(run_remote_root "${command_prefix}curl -fsSL --max-time 10 '$endpoint'" 2>/dev/null)"; then
      country_code="$(printf '%s' "$country_code" | tr -d '\r\n')"
      printf '%s\t%s\n' "$country_code" "$endpoint"
      return 0
    fi
  done

  return 1
}

fetch_cdp_version_json() {
  run_remote_root "curl -fsSL --max-time 5 http://127.0.0.1:9222/json/version" 2>/dev/null
}

gluetun_ready() {
  run_remote_root "systemctl is-active --quiet radiobox-gluetun.service && podman logs gluetun 2>&1 | grep -qF '[ip getter] Public IP address is'" 2>/dev/null
}

gluetun_killswitch_enabled() {
  run_remote_root "grep -q '^GLUETUN_FIREWALL=on$' /etc/radiobox/gluetun.env && grep -q '^FIREWALL=on$' /etc/radiobox/gluetun.env" 2>/dev/null
}

gluetun_recently_activated() {
  local warmup_window_us

  warmup_window_us=$((GLUETUN_WARMUP_WINDOW_SECONDS * 1000000))

  run_remote_root "set -euo pipefail; active_enter=\$(systemctl show radiobox-gluetun.service -p ActiveEnterTimestampMonotonic --value); uptime_us=\$(awk '{printf \"%.0f\", \$1 * 1000000}' /proc/uptime); [[ -n \"\$active_enter\" && \"\$active_enter\" != \"0\" ]] && (( uptime_us >= active_enter )) && (( uptime_us - active_enter <= ${warmup_window_us} ))" 2>/dev/null
}

gluetun_probe_e_failure=''

check_gluetun_probe_e() {
  gluetun_probe_e_failure=''

  if ! run_remote_root "systemctl is-active --quiet radiobox-gluetun.service"; then
    gluetun_probe_e_failure="Probe E: radiobox-gluetun.service is not active"
    return 1
  fi

  # Gluetun's "VPN is up" line requires its ICMP healthcheck to pass, which
  # needs NET_RAW (we only grant NET_ADMIN). Probe instead for the public-IP
  # line, which Gluetun emits only after fetching its IP through the tunnel.
  if ! run_remote_root "podman logs gluetun 2>&1 | grep -qF '[ip getter] Public IP address is'"; then
    gluetun_probe_e_failure="Probe E: gluetun logs do not show a public IP confirmed through the tunnel"
    return 1
  fi

  if ! gluetun_killswitch_enabled; then
    gluetun_probe_e_failure="Probe E: gluetun env file does not keep the kill-switch enabled"
    return 1
  fi

  return 0
}

gluetun_bind_matches_live_namespace() {
  run_remote_root "set -euo pipefail; container_pid=\$(podman inspect -f '{{.State.Pid}}' gluetun); bind_inode=\$(stat -Lc '%i' /var/run/netns/bbc); target_inode=\$(stat -Lc '%i' /proc/\$container_pid/ns/net); [[ \"\$bind_inode\" == \"\$target_inode\" ]]" 2>/dev/null
}

fetch_container_netns_inode() {
  local container_name="$1"

  run_remote_root "set -euo pipefail; container_pid=\$(podman inspect -f '{{.State.Pid}}' ${container_name}); stat -Lc '%i' /proc/\$container_pid/ns/net" 2>/dev/null | tr -d '\r\n'
}

wait_for_bbc_rebind() {
  for _ in $(seq 1 30); do
    if gluetun_bind_matches_live_namespace; then
      return 0
    fi
    sleep 1
  done

  return 1
}

wait_for_cdp_recovery() {
  local cdp_json

  for _ in $(seq 1 30); do
    if cdp_json="$(fetch_cdp_version_json)"; then
      if printf '%s' "$cdp_json" | grep -q 'Browser' && printf '%s' "$cdp_json" | grep -q 'webSocketDebuggerUrl'; then
        printf '%s\n' "$cdp_json"
        return 0
      fi
    fi
    sleep 1
  done

  return 1
}

wait_for_gluetun_ready() {
  for _ in $(seq 1 30); do
    if gluetun_ready; then
      return 0
    fi
    sleep 1
  done

  return 1
}

wait_for_gluetun_probe_e() {
  local deadline

  deadline=$((SECONDS + GLUETUN_WARMUP_WINDOW_SECONDS))

  while true; do
    if check_gluetun_probe_e; then
      return 0
    fi

    if (( SECONDS >= deadline )); then
      return 1
    fi

    sleep "$GLUETUN_WARMUP_BACKOFF_SECONDS"
  done
}

chromium_container_count() {
  local count

  count="$(run_remote_root "podman ps -a --filter name=radiobox-bbc-chromium --format '{{.Names}}' | grep -cx '^radiobox-bbc-chromium$' || true" 2>/dev/null)"
  printf '%s\n' "${count:-0}"
}

if [[ ! -f "$ENV_FILE" ]]; then
  die "$ENV_FILE not found. Reuse the same VM target env file as deploy/vm/deploy_vm.py."
fi

load_vm_target

namespace_present=true
interface_summary=""
gluetun_bind_matches=false

if run_remote_root "ip netns list | grep -q '^bbc\\b'"; then
  interface_summary="$(run_remote_root "set -o pipefail && ip netns exec bbc ip -o link show | awk -F': ' '{print \$2}' | sed 's/@.*//' | sort" 2>/dev/null || true)"
  if gluetun_bind_matches_live_namespace; then
    gluetun_bind_matches=true
  fi

  if printf '%s\n' "$interface_summary" | grep -qx 'lo' && printf '%s\n' "$interface_summary" | grep -Eqx 'tun0|wg0' && [[ "$gluetun_bind_matches" == true ]]; then
    probe_pass "Probe D: bbc namespace present, exposes Gluetun interfaces, and is bound to the live gluetun container"
  else
    probe_fail "Probe D: expected lo plus tun0/wg0 and a live Gluetun bind, found interfaces ${interface_summary//$'\n'/,}"
  fi
else
  namespace_present=false
  probe_fail "Probe D: bbc namespace missing or inaccessible"
fi

if [[ "$namespace_present" == true ]]; then
  if bbc_probe="$(fetch_country_code "ip netns exec bbc ")"; then
    IFS=$'\t' read -r bbc_country bbc_endpoint <<< "$bbc_probe"
    if [[ "$bbc_country" == "GB" ]]; then
      probe_pass "Probe A: bbc egress country is GB via ${bbc_endpoint#https://}"
    else
      probe_fail "Probe A: expected GB from bbc egress, got ${bbc_country:-<empty>} via ${bbc_endpoint#https://}"
    fi
  else
    probe_fail "Probe A: both country-code endpoints failed from bbc namespace"
  fi
else
  probe_fail "Probe A: skipped because bbc namespace is missing"
fi

if root_probe="$(fetch_country_code "")"; then
  IFS=$'\t' read -r root_country root_endpoint <<< "$root_probe"
  probe_pass "Probe B: root netns egress country is $root_country via ${root_endpoint#https://}"
else
  probe_fail "Probe B: root netns country probe failed on both ifconfig.co and ipinfo.io"
fi

host_lan_ip="$(run_remote_root "ip route show default | awk '{print \$3; exit}'" 2>/dev/null || true)"
if [[ -z "$host_lan_ip" ]]; then
  probe_fail "Probe C: could not derive root default gateway"
elif [[ "$namespace_present" != true ]]; then
  probe_fail "Probe C: skipped because bbc namespace is missing"
elif run_remote_root "ip netns exec bbc curl -sI --max-time 5 http://$host_lan_ip >/dev/null 2>&1"; then
  probe_fail "Probe C: bbc reached LAN address $host_lan_ip"
else
  probe_pass "Probe C: bbc cannot reach LAN address $host_lan_ip"
fi

if gluetun_recently_activated; then
  if wait_for_gluetun_probe_e; then
    probe_pass "Probe E: radiobox-gluetun.service is active, public IP confirmed through tunnel, and the kill-switch env is enabled"
  else
    probe_fail "$gluetun_probe_e_failure"
  fi
elif check_gluetun_probe_e; then
  probe_pass "Probe E: radiobox-gluetun.service is active, public IP confirmed through tunnel, and the kill-switch env is enabled"
else
  probe_fail "$gluetun_probe_e_failure"
fi

gluetun_id="$(run_remote_root "podman inspect gluetun --format '{{.Id}}'" 2>/dev/null | tr -d '\r\n' || true)"
chromium_network_mode="$(run_remote_root "podman inspect radiobox-bbc-chromium --format '{{.HostConfig.NetworkMode}}'" 2>/dev/null || true)"
if [[ "$chromium_network_mode" == "container:gluetun" || ( -n "$gluetun_id" && "$chromium_network_mode" == "container:${gluetun_id}" ) ]]; then
  probe_pass "Probe F: Chromium container shares Gluetun's network namespace"
else
  probe_fail "Probe F: expected Chromium network mode to target Gluetun, got ${chromium_network_mode:-<empty>}"
fi

gluetun_namespace_inode="$(fetch_container_netns_inode gluetun || true)"
chromium_namespace_inode="$(fetch_container_netns_inode radiobox-bbc-chromium || true)"
if [[ -n "$gluetun_namespace_inode" && "$chromium_namespace_inode" == "$gluetun_namespace_inode" && "$gluetun_bind_matches" == true ]]; then
  probe_pass "Probe G: Chromium container shares the bbc/Gluetun network namespace inode"
else
  probe_fail "Probe G: expected Chromium and Gluetun to share the bbc namespace inode, got chromium=${chromium_namespace_inode:-<empty>} gluetun=${gluetun_namespace_inode:-<empty>}"
fi

if cdp_json="$(fetch_cdp_version_json)"; then
  if printf '%s' "$cdp_json" | grep -q 'Browser' && printf '%s' "$cdp_json" | grep -q 'webSocketDebuggerUrl'; then
    probe_pass "Probe H: CDP is reachable from root on 127.0.0.1:9222"
  else
    probe_fail "Probe H: CDP JSON is missing Browser/webSocketDebuggerUrl fields"
  fi
else
  probe_fail "Probe H: could not reach CDP on 127.0.0.1:9222 from root"
fi

if [[ -z "${VM_HOST:-}" ]]; then
  probe_fail "Probe I: VM_HOST is not set; cannot verify that CDP stays loopback-only"
elif curl -fsSL --max-time 5 "http://${VM_HOST}:9222/json/version" >/dev/null 2>&1; then
  probe_fail "Probe I: CDP was reachable from the LAN at http://${VM_HOST}:9222/json/version"
else
  probe_pass "Probe I: CDP is not exposed on the guest LAN address"
fi

if run_remote_root "systemctl reset-failed radiobox-gluetun.service radiobox-bbc-netns.service radiobox-bbc-chromium.service >/dev/null 2>&1 || true; systemctl restart radiobox-gluetun"; then
  if wait_for_bbc_rebind; then
    probe_pass "Probe J: bbc netns helper recovered automatically after a Gluetun restart"
  else
    probe_fail "Probe J: bbc netns helper did not rebind to the live Gluetun container after restart"
  fi

  if cdp_json_after_restart="$(wait_for_cdp_recovery)"; then
    probe_pass "Probe K: CDP became reachable again within 30 seconds after a Gluetun restart"
  else
    probe_fail "Probe K: CDP did not recover on 127.0.0.1:9222 within 30 seconds after a Gluetun restart"
  fi

  if ! wait_for_gluetun_ready; then
    probe_fail "Probe K: Gluetun did not confirm tunnel readiness within 30 seconds after restart"
  fi

  chromium_container_total="$(chromium_container_count)"
  if [[ "$chromium_container_total" == "1" ]]; then
    probe_pass "Probe L: forced restart left exactly one Chromium container"
  else
    probe_fail "Probe L: expected exactly one Chromium container after forced restart, found ${chromium_container_total:-0}"
  fi
else
  probe_fail "Probe J: failed to restart radiobox-gluetun.service"
  probe_fail "Probe K: skipped because radiobox-gluetun.service restart failed"
  probe_fail "Probe L: skipped because radiobox-gluetun.service restart failed"
fi

if (( failures > 0 )); then
  die "$failures verification probe(s) failed. Run deploy/satellite/setup.sh to provision or repair the guest. For Gluetun-specific failures inspect 'journalctl -u radiobox-gluetun.service -n 200 --no-pager' and 'podman logs gluetun'. $CHROMIUM_LOG_HINT"
fi

log "All verification probes passed."