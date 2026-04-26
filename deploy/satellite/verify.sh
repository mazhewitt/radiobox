#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ENV_FILE="$REPO_ROOT/vm-service/.env"

source "$REPO_ROOT/deploy/lib/remote.sh"

failures=0
PRIMARY_COUNTRY_ENDPOINT="https://ifconfig.co/country-iso"
FALLBACK_COUNTRY_ENDPOINT="https://ipinfo.io/country"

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

if [[ ! -f "$ENV_FILE" ]]; then
  die "$ENV_FILE not found. Reuse the same VM target env file as deploy/vm/deploy_vm.py."
fi

load_vm_target

namespace_present=true
interface_summary=""
gluetun_bind_matches=false

if run_remote_root "ip netns list | grep -q '^bbc\\b'"; then
  interface_summary="$(run_remote_root "set -o pipefail && ip netns exec bbc ip -o link show | awk -F': ' '{print \$2}' | sed 's/@.*//' | sort" 2>/dev/null || true)"
  if run_remote_root "set -euo pipefail; container_pid=\$(podman inspect -f '{{.State.Pid}}' gluetun); bind_inode=\$(stat -Lc '%i' /var/run/netns/bbc); target_inode=\$(stat -Lc '%i' /proc/\$container_pid/ns/net); [[ \"\$bind_inode\" == \"\$target_inode\" ]]"; then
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

if run_remote_root "systemctl is-active --quiet radiobox-gluetun.service"; then
  # Gluetun's "VPN is up" line requires its ICMP healthcheck to pass, which
  # needs NET_RAW (we only grant NET_ADMIN). Probe instead for the public-IP
  # line, which Gluetun emits only after fetching its IP through the tunnel.
  if run_remote_root "podman logs gluetun 2>&1 | grep -qF '[ip getter] Public IP address is'"; then
    if run_remote_root "grep -q '^GLUETUN_FIREWALL=on$' /etc/radiobox/gluetun.env && grep -q '^FIREWALL=on$' /etc/radiobox/gluetun.env"; then
      probe_pass "Probe E: radiobox-gluetun.service is active, public IP confirmed through tunnel, and the kill-switch env is enabled"
    else
      probe_fail "Probe E: gluetun env file does not keep the kill-switch enabled"
    fi
  else
    probe_fail "Probe E: gluetun logs do not show a public IP confirmed through the tunnel"
  fi
else
  probe_fail "Probe E: radiobox-gluetun.service is not active"
fi

if (( failures > 0 )); then
  die "$failures verification probe(s) failed. Run deploy/satellite/setup.sh to provision or repair the guest. For Gluetun-specific failures inspect 'journalctl -u radiobox-gluetun.service -n 200 --no-pager' and 'podman logs gluetun'."
fi

log "All verification probes passed."