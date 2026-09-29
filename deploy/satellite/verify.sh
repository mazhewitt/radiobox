#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

source "$REPO_ROOT/deploy/lib/remote.sh"

failures=0
PRIMARY_COUNTRY_ENDPOINT="https://ifconfig.co/country-iso"
FALLBACK_COUNTRY_ENDPOINT="https://ipinfo.io/country"
GLUETUN_CONTAINER_NAME="radiobox-gluetun"
CHROMIUM_CONTAINER_NAME="radiobox-bbc-chromium"
RESOLVER_CONTAINER_NAME="radiobox-resolver"
ORCHESTRATOR_CONTAINER_NAME="radiobox-orchestrator"
PIPER_CONTAINER_NAME="radiobox-piper"
WAKEWORD_CONTAINER_NAME="radiobox-wakeword"
ORCHESTRATOR_LOG_HINT="For orchestrator-specific failures inspect 'journalctl -u radiobox-orchestrator.service -n 50 --no-pager' and 'podman logs radiobox-orchestrator'."
GLUETUN_IMAGE_PREFIX="localhost/radiobox-gluetun:"
CHROMIUM_IMAGE_PREFIX="localhost/radiobox-bbc-chromium:"
RESOLVER_IMAGE_PREFIX="localhost/radiobox-resolver:"
ORCHESTRATOR_IMAGE_PREFIX="localhost/radiobox-orchestrator:"
PIPER_IMAGE_PREFIX="localhost/radiobox-piper:"
WAKEWORD_IMAGE_PREFIX="localhost/radiobox-wakeword:"
CHROMIUM_LOG_HINT="For Chromium-specific failures inspect 'journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager' and 'podman logs radiobox-bbc-chromium'."
RESOLVER_LOG_HINT="For resolver-specific failures inspect 'journalctl -u radiobox-resolver.service -n 50 --no-pager' and 'podman logs radiobox-resolver'."
PIPER_LOG_HINT="For Piper-specific failures inspect 'journalctl -u radiobox-piper.service -n 50 --no-pager' and 'podman logs radiobox-piper'."
WAKEWORD_LOG_HINT="For wakeword-specific failures inspect 'journalctl -u radiobox-wakeword.service -n 80 --no-pager' and 'podman logs radiobox-wakeword'."
PIPER_PORT="8091"
ORCHESTRATOR_PORT="8080"
GLUETUN_WARMUP_WINDOW_SECONDS=60
GLUETUN_WARMUP_BACKOFF_SECONDS=5

load_vm_target() {
  load_vm_target_from_env

  GLUETUN_IMAGE_REF="${GLUETUN_IMAGE_REF:-$(read_remote_quadlet_image_ref radiobox-gluetun)}"
  CHROMIUM_IMAGE_REF="${CHROMIUM_IMAGE_REF:-$(read_remote_quadlet_image_ref radiobox-bbc-chromium)}"
  RESOLVER_IMAGE_REF="${RESOLVER_IMAGE_REF:-$(read_remote_quadlet_image_ref radiobox-resolver)}"
  ORCHESTRATOR_IMAGE_REF="${ORCHESTRATOR_IMAGE_REF:-$(read_remote_quadlet_image_ref radiobox-orchestrator)}"
  PIPER_IMAGE_REF="${PIPER_IMAGE_REF:-$(read_remote_quadlet_image_ref radiobox-piper)}"
  WAKEWORD_IMAGE_REF="${WAKEWORD_IMAGE_REF:-$(read_remote_quadlet_image_ref radiobox-wakeword)}"
}

read_remote_env_value() {
  local env_name="$1"
  local key="$2"

  run_remote_root "awk -F= -v key='$key' '\$1 == key { sub(/^[^=]*=/, \"\", \$0); print \$0; exit }' /etc/radiobox/${env_name}.env" 2>/dev/null | tr -d '\r\n'
}

read_remote_quadlet_image_ref() {
  local unit_name="$1"

  run_remote_root "awk -F= '/^Image=/{print \$2; exit}' /etc/containers/systemd/${unit_name}.container" 2>/dev/null | tr -d '\r\n'
}

remote_quadlet_has_image_prefix() {
  local unit_name="$1"
  local image_prefix="$2"

  run_remote_root "grep -q '^Image=${image_prefix}' /etc/containers/systemd/${unit_name}.container" 2>/dev/null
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

# Query BBC's userinfo endpoint from inside the bbc netns and extract the
# X-Ip_is_uk_combined value. This is the field BBC's Sounds SPA actually uses
# to decide UK-content eligibility — a stricter and more useful signal than a
# pure GeoIP lookup (which can disagree with BBC's combined IP score).
fetch_bbc_uk_eligibility() {
  local command_prefix="$1"
  local response

  response="$(run_remote_root "${command_prefix}curl -fsSL --max-time 10 -H 'Accept-Language: en-GB' https://www.bbc.co.uk/userinfo" 2>/dev/null)" || return 1
  python3 -c "import json,sys; d=json.loads(sys.argv[1]); print(d.get('X-Ip_is_uk_combined','')+'\t'+d.get('X-Country',''))" "$response" 2>/dev/null
}

fetch_cdp_version_json() {
  run_remote_root "curl -fsSL --max-time 5 http://127.0.0.1:${BBC_CDP_PORT}/json/version" 2>/dev/null
}

gluetun_ready() {
  run_remote_root "systemctl is-active --quiet radiobox-gluetun.service && podman exec ${GLUETUN_CONTAINER_NAME} wget -qO- --timeout=5 ${GLUETUN_HEALTH_URL} >/dev/null" 2>/dev/null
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

  if ! run_remote_root "podman exec ${GLUETUN_CONTAINER_NAME} wget -qO- --timeout=5 ${GLUETUN_HEALTH_URL} >/dev/null"; then
    gluetun_probe_e_failure="Probe E: gluetun health endpoint is not ready"
    return 1
  fi

  if ! gluetun_killswitch_enabled; then
    gluetun_probe_e_failure="Probe E: gluetun env file does not keep the kill-switch enabled"
    return 1
  fi

  return 0
}

gluetun_effective_tunnel_active() {
  [[ "${bbc_country:-}" == "GB" ]] \
    && run_remote_root "systemctl is-active --quiet radiobox-gluetun.service" 2>/dev/null \
    && gluetun_killswitch_enabled
}

gluetun_bind_matches_live_namespace() {
  run_remote_root "set -euo pipefail; container_pid=\$(podman inspect -f '{{.State.Pid}}' ${GLUETUN_CONTAINER_NAME}); bind_inode=\$(stat -Lc '%i' /var/run/netns/bbc); target_inode=\$(stat -Lc '%i' /proc/\$container_pid/ns/net); [[ \"\$bind_inode\" == \"\$target_inode\" ]]" 2>/dev/null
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

  count="$(run_remote_root "podman ps -a --filter name=${CHROMIUM_CONTAINER_NAME} --format '{{.Names}}' | grep -cx '^${CHROMIUM_CONTAINER_NAME}$' || true" 2>/dev/null)"
  printf '%s\n' "${count:-0}"
}

quadlet_sources_are_canonical() {
  remote_quadlet_has_image_prefix radiobox-gluetun "$GLUETUN_IMAGE_PREFIX" \
    && remote_quadlet_has_image_prefix radiobox-bbc-chromium "$CHROMIUM_IMAGE_PREFIX" \
    && remote_quadlet_has_image_prefix radiobox-resolver "$RESOLVER_IMAGE_PREFIX" \
    && remote_quadlet_has_image_prefix radiobox-orchestrator "$ORCHESTRATOR_IMAGE_PREFIX" \
    && remote_quadlet_has_image_prefix radiobox-piper "$PIPER_IMAGE_PREFIX" \
    && remote_quadlet_has_image_prefix radiobox-wakeword "$WAKEWORD_IMAGE_PREFIX"
}

orchestrator_health_reachable() {
  curl -fsSL --max-time 10 "http://${VM_HOST}:8080/health" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); resolver=d.get('resolver') or {}; tts=d.get('tts') or {}; assert isinstance(d.get('orchestrator',{}).get('running'),bool) and isinstance(d.get('ollama',{}).get('reachable'),bool) and isinstance(resolver.get('reachable'),bool) and isinstance(tts.get('reachable'),bool) and isinstance(tts.get('base_url'),str) and isinstance(tts.get('last_check'),str) and isinstance(tts.get('enabled'),bool)" 2>/dev/null
}

orchestrator_health_guest_reachable() {
  run_remote_root "curl -fsSL --max-time 10 http://127.0.0.1:8080/health" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); resolver=d.get('resolver') or {}; tts=d.get('tts') or {}; assert isinstance(d.get('orchestrator',{}).get('running'),bool) and isinstance(d.get('ollama',{}).get('reachable'),bool) and isinstance(resolver.get('reachable'),bool) and isinstance(tts.get('reachable'),bool) and isinstance(tts.get('base_url'),str) and isinstance(tts.get('last_check'),str) and isinstance(tts.get('enabled'),bool)" 2>/dev/null
}

vm_host_is_loopback() {
  [[ "${VM_HOST:-}" == "localhost" || "${VM_HOST:-}" == "127.0.0.1" || "${VM_HOST:-}" == "::1" ]]
}

orchestrator_network_mode_is_host() {
  [[ "$(run_remote_root "podman inspect ${ORCHESTRATOR_CONTAINER_NAME} --format '{{.HostConfig.NetworkMode}}'" 2>/dev/null || true)" == "host" ]]
}

quadlet_generator_visible() {
  local unit_name="$1"
  run_remote_root "systemctl cat '${unit_name}' | grep -q '/run/systemd/generator/${unit_name}'" 2>/dev/null
}

# Every unit in the manifest's VERIFY_UNITS (group_vars radiobox_guarded_units)
# must resolve to Quadlet generator output — no hard-coded unit list here.
manifest_units_generator_visible() {
  local unit
  for unit in ${VERIFY_UNITS}; do
    quadlet_generator_visible "${unit}.service" || return 1
  done
}

legacy_units_absent() {
  run_remote_root "[[ ! -e /etc/systemd/system/radiobox-gluetun.service && ! -e /etc/systemd/system/radiobox-bbc-chromium.service && ! -e /etc/systemd/system/resolver.service ]]" 2>/dev/null
}

legacy_quadlet_stack_absent() {
  run_remote_root "set -euo pipefail; [[ ! -e /etc/containers/systemd/gluetun.container && ! -e /etc/containers/systemd/bbc-chromium.container && ! -e /etc/containers/systemd/resolver.container ]]; ! systemctl list-unit-files --no-legend | grep -Eq '^(gluetun|bbc-chromium|resolver)\\.service[[:space:]]'; ! podman ps -a --format '{{.Names}}' | grep -Eq '^(gluetun|bbc-chromium|resolver)$'" 2>/dev/null
}

legacy_radiobox_resolver_absent() {
  run_remote_root "set -euo pipefail; [[ ! -e /etc/containers/systemd/radiobox-vm-service.container ]]; ! systemctl list-unit-files --no-legend | grep -Eq '^radiobox-vm-service\\.service[[:space:]]'; ! podman ps -a --format '{{.Names}}' | grep -Eq '^radiobox-vm-service$'" 2>/dev/null
}

resolver_health_reachable() {
  run_remote_root "curl -fsSL --max-time 10 ${RESOLVER_HEALTH_URL}" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); assert isinstance(d.get('resolver',{}).get('running'),bool) and isinstance(d.get('vpn',{}).get('connected'),bool) and isinstance(d.get('browser',{}).get('running'),bool)"
}

resolver_vpn_ready() {
  run_remote_root "curl -fsSL --max-time 10 ${RESOLVER_HEALTH_URL}" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); vpn=d.get('vpn') or {}; assert vpn.get('connected') is True and vpn.get('detected_country') == 'GB'" 2>/dev/null
}

wait_for_resolver_vpn_ready() {
  for _ in $(seq 1 24); do
    if resolver_vpn_ready; then
      return 0
    fi
    sleep 5
  done

  return 1
}

resolver_network_mode_is_container() {
  local resolver_mode
  local gluetun_id

  resolver_mode="$(run_remote_root "podman inspect ${RESOLVER_CONTAINER_NAME} --format '{{.HostConfig.NetworkMode}}'" 2>/dev/null || true)"
  gluetun_id="$(run_remote_root "podman inspect ${GLUETUN_CONTAINER_NAME} --format '{{.Id}}'" 2>/dev/null | tr -d '\r\n' || true)"

  [[ "$resolver_mode" == "container:${GLUETUN_CONTAINER_NAME}" || ( -n "$gluetun_id" && "$resolver_mode" == "container:${gluetun_id}" ) ]]
}

resolver_host_3000_bound() {
  run_remote_root "ss -lntp '( sport = :3000 )' | grep -Eq '127\\.0\\.0\\.1:3000'" 2>/dev/null
}

lima_audio_backend_ready() {
  run_remote_root "test -c /dev/snd/controlC0 && aplay -l 2>/dev/null | grep -q '^card [0-9]\+:'" 2>/dev/null
}

lima_container_audio_backend_ready() {
  run_remote_root "podman run --rm --pull=always --device /dev/snd docker.io/library/debian:bookworm-slim sh -lc 'apt-get update >/dev/null 2>&1 && apt-get install -y --no-install-recommends alsa-utils >/dev/null 2>&1 && aplay -l 2>/dev/null | grep -q \"^card [0-9]\\+:\"'" 2>/dev/null
}

resolver_live_radio_smoke() {
  local payload
  local observed_url

  for _ in $(seq 1 15); do
    if payload="$(run_remote_root "curl -fsS --max-time 10 -X POST http://127.0.0.1:3000/resolve -H 'content-type: application/json' -d '{\"kind\":\"live_radio\",\"name\":\"radio4\"}'" 2>/dev/null)"; then
      observed_url="$(printf '%s' "$payload" | python3 -c "import json,sys; d=json.load(sys.stdin); print(d.get('stream_url') or '')" 2>/dev/null || true)"
      if printf '%s' "$payload" | python3 -c "
import re, sys, json
d = json.load(sys.stdin)
assert d.get('tier') == 'tier2', f'unexpected tier: {d.get(\"tier\")}'
url = d.get('stream_url') or ''
assert re.search(r'/hls/uk/.+/aks/bbc_radio_fourfm\\.m3u8$', url), f'stream_url does not match UK Akamai pattern: {url!r}'
" 2>/dev/null; then
        return 0
      fi
    fi
    sleep 2
  done

  printf 'Probe R2 failed: observed stream_url=%s\n' "${observed_url:-<no response>}" >&2
  return 1
}

if ! vm_target_is_configured; then
  die "No deployment target configured. Set VM_INSTANCE_NAME for Lima or VM_HOST/VM_USER[/VM_PORT] for SSH."
fi

load_vm_target

# Unit list, health URLs, ports and XVF USB id rendered from group_vars
# (env_rendering → verify-manifest.env). No fallback: absent = not deployed.
if ! load_verify_manifest; then
  exit 1
fi

if quadlet_sources_are_canonical; then
  probe_pass "Probe M: Quadlet sources are present with expected Gluetun, Chromium, resolver, orchestrator, Piper, and wakeword image refs"
else
  probe_fail "Probe M: expected canonical Quadlet sources with substituted image refs under /etc/containers/systemd"
fi

if manifest_units_generator_visible; then
  probe_pass "Probe N: manifest units (${VERIFY_UNITS}) resolve to Quadlet generator output"
else
  probe_fail "Probe N: expected systemctl cat for every manifest unit (${VERIFY_UNITS}) to reference /run/systemd/generator"
fi

if legacy_units_absent; then
  probe_pass "Probe O: legacy handwritten service unit files are absent"
else
  probe_fail "Probe O: legacy handwritten service unit files still exist under /etc/systemd/system"
fi

if legacy_quadlet_stack_absent; then
  probe_pass "Probe O2: legacy unprefixed Quadlet sources, units, and containers are absent"
else
  probe_fail "Probe O2: legacy unprefixed Quadlet stack still present (gluetun/bbc-chromium/resolver)"
fi

if legacy_radiobox_resolver_absent; then
  probe_pass "Probe O3: legacy radiobox-resolver unit/source/container are absent"
else
  probe_fail "Probe O3: legacy radiobox-resolver artifacts still present on guest"
fi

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
  if bbc_probe="$(fetch_bbc_uk_eligibility "ip netns exec bbc ")"; then
    IFS=$'\t' read -r bbc_uk_combined bbc_country <<< "$bbc_probe"
    if [[ "$bbc_uk_combined" == "yes" ]]; then
      probe_pass "Probe A: bbc egress is UK-eligible via bbc.co.uk/userinfo (X-Country=$bbc_country, X-Ip_is_uk_combined=yes)"
    else
      probe_fail "Probe A: bbc egress is not UK-eligible (X-Country=${bbc_country:-<empty>}, X-Ip_is_uk_combined=${bbc_uk_combined:-<empty>}); BBC's Akamai feed has flagged this VPN exit"
    fi
  else
    probe_fail "Probe A: bbc.co.uk/userinfo unreachable from bbc namespace"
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
    probe_pass "Probe E: radiobox-gluetun.service is active, health endpoint is ready, and the kill-switch env is enabled"
  elif gluetun_effective_tunnel_active; then
    probe_pass "Probe E: radiobox-gluetun.service is active, bbc egress is GB, and the kill-switch env is enabled"
  else
    probe_fail "$gluetun_probe_e_failure"
  fi
elif check_gluetun_probe_e; then
  probe_pass "Probe E: radiobox-gluetun.service is active, health endpoint is ready, and the kill-switch env is enabled"
elif gluetun_effective_tunnel_active; then
  probe_pass "Probe E: radiobox-gluetun.service is active, bbc egress is GB, and the kill-switch env is enabled"
else
  probe_fail "$gluetun_probe_e_failure"
fi

gluetun_id="$(run_remote_root "podman inspect ${GLUETUN_CONTAINER_NAME} --format '{{.Id}}'" 2>/dev/null | tr -d '\r\n' || true)"
chromium_network_mode="$(run_remote_root "podman inspect ${CHROMIUM_CONTAINER_NAME} --format '{{.HostConfig.NetworkMode}}'" 2>/dev/null || true)"
if [[ "$chromium_network_mode" == "container:${GLUETUN_CONTAINER_NAME}" || ( -n "$gluetun_id" && "$chromium_network_mode" == "container:${gluetun_id}" ) ]]; then
  probe_pass "Probe F: Chromium container shares Gluetun's network namespace"
else
  probe_fail "Probe F: expected Chromium network mode to target Gluetun, got ${chromium_network_mode:-<empty>}"
fi

gluetun_namespace_inode="$(fetch_container_netns_inode ${GLUETUN_CONTAINER_NAME} || true)"
chromium_namespace_inode="$(fetch_container_netns_inode ${CHROMIUM_CONTAINER_NAME} || true)"
if [[ -n "$gluetun_namespace_inode" && "$chromium_namespace_inode" == "$gluetun_namespace_inode" && "$gluetun_bind_matches" == true ]]; then
  probe_pass "Probe G: Chromium container shares the bbc/Gluetun network namespace inode"
else
  probe_fail "Probe G: expected Chromium and Gluetun to share the bbc namespace inode, got chromium=${chromium_namespace_inode:-<empty>} gluetun=${gluetun_namespace_inode:-<empty>}"
fi

if cdp_json="$(fetch_cdp_version_json)"; then
  if printf '%s' "$cdp_json" | grep -q 'Browser' && printf '%s' "$cdp_json" | grep -q 'webSocketDebuggerUrl'; then
    probe_pass "Probe H: CDP is reachable from root on 127.0.0.1:${BBC_CDP_PORT}"
  else
    probe_fail "Probe H: CDP JSON is missing Browser/webSocketDebuggerUrl fields"
  fi
else
  probe_fail "Probe H: could not reach CDP on 127.0.0.1:${BBC_CDP_PORT} from root"
fi

if [[ -z "${VM_HOST:-}" ]]; then
  probe_fail "Probe I: VM_HOST is not set; cannot verify that CDP stays loopback-only"
elif vm_host_is_loopback; then
  probe_pass "Probe I: skipped LAN exposure check because VM_HOST=${VM_HOST} is a Lima loopback forward"
elif ! guest_answers "$VM_HOST" "$ORCHESTRATOR_PORT"; then
  # Positive control: a stale VM_HOST makes every "port is NOT exposed"
  # assertion true for free. Untestable, so it must not read green.
  probe_fail "Probe I: skipped — no positive control: ${VM_HOST} does not answer on :${ORCHESTRATOR_PORT}"
elif curl -fsSL --max-time 5 "http://${VM_HOST}:${BBC_CDP_PORT}/json/version" >/dev/null 2>&1; then
  probe_fail "Probe I: CDP was reachable from the LAN at http://${VM_HOST}:${BBC_CDP_PORT}/json/version"
else
  probe_pass "Probe I: CDP is not exposed on the guest LAN address"
fi

if [[ "$VM_PROVIDER" == "lima" ]]; then
  if run_remote_root "test -c /dev/snd/controlC0" 2>/dev/null; then
    if lima_audio_backend_ready; then
      probe_pass "Probe P0: Lima guest exposes a local ALSA playback backend (/dev/snd + aplay -l)"
    else
      probe_fail "Probe P0: /dev/snd exists but ALSA playback checks failed. Check guest audio setup."
    fi

    if lima_container_audio_backend_ready; then
      probe_pass "Probe P1: throwaway container can access host ALSA backend via /dev/snd and run aplay -l"
    else
      probe_fail "Probe P1: container-level ALSA passthrough check failed (podman --device /dev/snd + aplay -l). Ensure container device passthrough and package install path are working."
    fi
  else
    probe_pass "Probe P0: Lima guest has no /dev/snd; ALSA playback checks skipped on null-audio hosts (vz)"
    probe_pass "Probe P1: container ALSA passthrough check skipped because host has no /dev/snd (vz)"
  fi
fi

if resolver_health_reachable; then
  probe_pass "Probe P: resolver /health is reachable on guest root loopback with expected shape"
else
  probe_fail "Probe P: resolver /health was not reachable at ${RESOLVER_HEALTH_URL} on the guest"
fi

if run_remote_root "systemctl is-active --quiet radiobox-resolver.service"; then
  probe_pass "Probe P2: radiobox-resolver.service is active"
else
  probe_fail "Probe P2: radiobox-resolver.service is not active — check: $RESOLVER_LOG_HINT"
fi

if resolver_network_mode_is_container; then
  probe_pass "Probe Q: resolver container joins Gluetun network namespace"
else
  probe_fail "Probe Q: expected radiobox-resolver network mode to target container:radiobox-gluetun"
fi

if resolver_host_3000_bound; then
  probe_pass "Probe R: loopback listener on 127.0.0.1:3000 is present"
else
  probe_fail "Probe R: expected loopback listener on 127.0.0.1:3000"
fi

  # ── Slice 7: playback probes ────────────────────────────────────────────────

  if run_remote_root "podman exec ${RESOLVER_CONTAINER_NAME} sh -lc 'command -v mpv'" >/dev/null 2>&1; then
    probe_pass "Probe S7: mpv binary is present in the resolver container"
  else
    probe_fail "Probe S7: mpv not found in resolver container — check: $RESOLVER_LOG_HINT"
  fi

  if run_remote_root "test -c /dev/snd/controlC0" 2>/dev/null; then
    if run_remote_root "grep -q 'AddDevice=/dev/snd' /etc/containers/systemd/radiobox-resolver.container" 2>/dev/null; then
      probe_pass "Probe S8: resolver Quadlet contains AddDevice=/dev/snd on audio-capable hosts"
    else
      probe_fail "Probe S8: resolver Quadlet missing AddDevice=/dev/snd on audio-capable host — check: cat /etc/containers/systemd/radiobox-resolver.container"
    fi
  else
    if run_remote_root "! grep -q 'AddDevice=/dev/snd' /etc/containers/systemd/radiobox-resolver.container" 2>/dev/null; then
      probe_pass "Probe S8: resolver Quadlet omits AddDevice=/dev/snd on null-audio hosts"
    else
      probe_fail "Probe S8: resolver Quadlet unexpectedly includes AddDevice=/dev/snd on null-audio host"
    fi
  fi

  if resolver_live_radio_smoke; then
    probe_pass "Probe R2: POST /resolve live_radio smoke returns tier2 with UK Akamai HLS URL (hls/uk/.../aks/bbc_radio_fourfm.m3u8)"
  else
    probe_fail "Probe R2: resolver /resolve smoke failed — stream_url must match hls/uk/.+/aks/bbc_radio_fourfm.m3u8; if VPN is not UK-eligible Probe A will also fail — check: $RESOLVER_LOG_HINT"
  fi

  # R3: segment reachability — resolve the URL, follow master→child manifest,
  # HEAD the first .ts segment from inside bbc netns. Catches the silent-failure
  # mode where the manifest is reachable but Akamai is 403'ing segments due to
  # IP ineligibility (X-Ip_is_uk_combined: no).
  resolver_live_radio_segment_smoke() {
    local master_url child_url segment_url
    local master_body child_body

    master_url="$(run_remote_root "curl -fsS --max-time 10 -X POST http://127.0.0.1:3000/resolve -H 'content-type: application/json' -d '{\"kind\":\"live_radio\",\"name\":\"radio4\"}'" 2>/dev/null \
      | python3 -c "import json,sys; d=json.load(sys.stdin); print(d.get('stream_url') or '')" 2>/dev/null || true)"
    [[ -n "$master_url" ]] || return 1

    # Fetch master manifest from bbc netns; must be 200.
    master_body="$(run_remote_root "ip netns exec bbc curl -fsSL --max-time 10 -H 'Accept-Language: en-GB' '$master_url'" 2>/dev/null)" || return 1

    # Extract first child manifest URL (lines starting with https://).
    child_url="$(printf '%s\n' "$master_body" | grep -m1 '^https://' || true)"
    [[ -n "$child_url" ]] || return 1

    # Fetch child manifest from bbc netns; must be 200.
    child_body="$(run_remote_root "ip netns exec bbc curl -fsSL --max-time 10 '$child_url'" 2>/dev/null)" || return 1

    # Extract first .ts segment URI; resolve against child manifest base URL.
    local segment_path child_base
    segment_path="$(printf '%s\n' "$child_body" | grep -m1 '\.ts$' || true)"
    [[ -n "$segment_path" ]] || return 1
    child_base="${child_url%/*}"
    segment_url="${child_base}/${segment_path}"

    # HEAD the segment; must return 200.
    run_remote_root "ip netns exec bbc curl -fsS --max-time 10 -I '$segment_url'" >/dev/null 2>&1 || return 1
  }

  if [[ "$namespace_present" == true ]]; then
    if resolver_live_radio_segment_smoke; then
      probe_pass "Probe R3: UK Akamai HLS master manifest, child manifest, and first segment all return 200 from bbc netns"
    else
      probe_fail "Probe R3: UK Akamai HLS segment reachability check failed — master or child manifest returned non-200, or Akamai is 403'ing segments (check Probe A: X-Ip_is_uk_combined) — check: $RESOLVER_LOG_HINT"
    fi
  else
    probe_fail "Probe R3: skipped because bbc namespace is missing"
  fi

  # S9: POST /play smoke — returns 200 with state field, no stream_url
  resolver_play_smoke_ok=false
  resolver_play_smoke_payload=""
  for _ in $(seq 1 15); do
    if resolver_play_smoke_payload="$(run_remote_root "curl -fsS --max-time 15 -X POST http://127.0.0.1:3000/play -H 'content-type: application/json' -d '{\"kind\":\"live_radio\",\"name\":\"radio4\"}'" 2>/dev/null)"; then
      if printf '%s' "$resolver_play_smoke_payload" | python3 -c "
import sys, json
d = json.load(sys.stdin)
assert 'state' in d, 'missing state'
assert 'stream_url' not in d, 'stream_url should not be in response'
assert d.get('state') in ('playing', 'loading', 'error'), f'unexpected state: {d[\"state\"]}'
" 2>/dev/null; then
        resolver_play_smoke_ok=true
        break
      fi
    fi
    sleep 2
  done

  if [[ "$resolver_play_smoke_ok" == true ]]; then
    probe_pass "Probe S9: POST /play live_radio smoke returns 200 with state and no stream_url"
  else
    probe_fail "Probe S9: POST /play smoke failed — check: $RESOLVER_LOG_HINT"
  fi

  # S10: GET /state smoke
  if run_remote_root "curl -fsS --max-time 5 http://127.0.0.1:3000/state" >/dev/null 2>&1; then
    probe_pass "Probe S10: GET /state is reachable"
  else
    probe_fail "Probe S10: GET /state not reachable — check: $RESOLVER_LOG_HINT"
  fi

  # S11: pause then state, stop then idle
  resolver_pause_stop_ok=false
  for _ in $(seq 1 10); do
    if run_remote_root "curl -fsS --max-time 5 -X POST http://127.0.0.1:3000/pause" >/dev/null 2>&1 && \
       run_remote_root "curl -fsS --max-time 5 -X POST http://127.0.0.1:3000/stop" >/dev/null 2>&1; then
      stop_state="$(run_remote_root "curl -fsS --max-time 5 http://127.0.0.1:3000/state" 2>/dev/null || true)"
      if printf '%s' "$stop_state" | python3 -c "import sys,json; d=json.load(sys.stdin); assert d.get('state') in ('idle','stopped','error'), f'unexpected: {d.get(\"state\")}'" 2>/dev/null; then
        resolver_pause_stop_ok=true
        break
      fi
    fi
    sleep 2
  done

  if [[ "$resolver_pause_stop_ok" == true ]]; then
    probe_pass "Probe S11: pause→stop→state transition works"
  else
    probe_fail "Probe S11: pause/stop transition failed — check: $RESOLVER_LOG_HINT"
  fi

# Probes J/K/L force-restart radiobox-gluetun (and with it bbc-netns, chromium,
# resolver and both relays). That is a recovery proof, not a health check, so a
# bare `make verify-pi` / `verify-vm` leaves it out; `make verify-pi-full` /
# `verify-vm-full` and the post-deploy verify run set RADIOBOX_VERIFY_INVASIVE=1.
run_gluetun_restart_probes() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe J: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)"
    probe_pass "Probe K: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); CDP restart recovery is only meaningful after the forced Gluetun restart"
    probe_pass "Probe L: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); the orphan-container count is only meaningful after the forced Gluetun restart"
    return 0
  fi

  if [[ "$VM_PROVIDER" == "lima" ]] && ! run_remote_root "test -c /dev/snd/controlC0" 2>/dev/null; then
    probe_pass "Probe J: forced Gluetun restart skipped on Lima vz fixture target"
    probe_pass "Probe K: CDP restart recovery skipped on Lima vz fixture target"
    probe_pass "Probe L: orphan-container restart probe skipped on Lima vz fixture target"
  elif run_remote_root "systemctl reset-failed radiobox-gluetun.service radiobox-bbc-netns.service radiobox-bbc-chromium.service >/dev/null 2>&1 || true; systemctl restart radiobox-gluetun"; then
    if wait_for_bbc_rebind; then
      probe_pass "Probe J: bbc netns helper recovered automatically after a Gluetun restart"
    else
      probe_fail "Probe J: bbc netns helper did not rebind to the live Gluetun container after restart"
    fi

    if cdp_json_after_restart="$(wait_for_cdp_recovery)"; then
      probe_pass "Probe K: CDP became reachable again within 30 seconds after a Gluetun restart"
    else
      probe_fail "Probe K: CDP did not recover on 127.0.0.1:${BBC_CDP_PORT} within 30 seconds after a Gluetun restart"
    fi

    if ! wait_for_gluetun_ready; then
      echo "NOTE: Gluetun did not re-emit its tunnel-readiness log line within 30 seconds after restart, but CDP recovery succeeded." >&2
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
}

run_gluetun_restart_probes

wait_for_resolver_vpn_ready || true

if (( failures > 0 )); then
  echo "NOTE: $failures probe(s) failed above; continuing with orchestrator probes before reporting final result." >&2
fi

if run_remote_root "systemctl is-active --quiet radiobox-orchestrator.service"; then
  probe_pass "Probe S: radiobox-orchestrator.service is active"
else
  probe_fail "Probe S: radiobox-orchestrator.service is not active — check: journalctl -u radiobox-orchestrator.service -n 50 --no-pager, podman logs radiobox-orchestrator"
fi

if [[ -z "${VM_HOST:-}" ]]; then
  probe_fail "Probe T: VM_HOST is not set; cannot verify orchestrator /health LAN reachability"
elif vm_host_is_loopback && orchestrator_health_guest_reachable; then
  probe_pass "Probe T: orchestrator /health is reachable on guest loopback for Lima target ${VM_HOST}"
elif orchestrator_health_reachable; then
  probe_pass "Probe T: orchestrator /health is reachable at http://${VM_HOST}:8080/health with resolver and TTS dependency objects"
else
  probe_fail "Probe T: orchestrator /health was not reachable or was missing resolver/TTS dependency fields at http://${VM_HOST}:8080/health — check: $ORCHESTRATOR_LOG_HINT"
fi

if orchestrator_network_mode_is_host; then
  probe_pass "Probe U: orchestrator container is running with host networking"
else
  probe_fail "Probe U: expected radiobox-orchestrator network mode to be host"
fi

if remote_quadlet_has_image_prefix radiobox-orchestrator "$ORCHESTRATOR_IMAGE_PREFIX"; then
  probe_pass "Probe V: orchestrator Quadlet source contains the canonical localhost/radiobox-orchestrator image repository"
else
  probe_fail "Probe V: orchestrator Quadlet source does not reference the canonical localhost/radiobox-orchestrator image repository"
fi

# ── Piper TTS probes ──────────────────────────────────────────────────────────

piper_image_present() {
  run_remote_root "podman image exists '$PIPER_IMAGE_REF'" 2>/dev/null
}

piper_service_active() {
  run_remote_root "systemctl is-active --quiet radiobox-piper.service" 2>/dev/null
}

piper_health_reachable() {
  run_remote_root "curl -fsSL --max-time 5 http://127.0.0.1:${PIPER_PORT}/health" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); assert d.get('ready') is True and isinstance(d.get('audio_out'),str) and isinstance(d.get('model_path'),str) and isinstance(d.get('voice'),str)" 2>/dev/null
}

piper_lan_unreachable() {
  [[ -n "${VM_HOST:-}" ]] && ! curl -fsSL --max-time 5 "http://${VM_HOST}:${PIPER_PORT}/health" >/dev/null 2>&1
}

# Mirrors env_rendering's "Set rendered audio output mode": when the host runs
# the PipeWire engine (deployed only under pipewire_enabled), every producer is
# a PipeWire client — piper renders RADIOBOX_TTS_AUDIO_OUT=pipewire and plays
# via pw-play over the shared socket volume, with NO /dev/snd of its own (the
# engine owns the card exclusively). The /dev/snd alsa/null detection applies
# only on legacy (pipewire-off) hosts. The engine unit is an independent deploy
# artifact, so probing it here does not just re-read the env under test.
pipewire_engine_active() {
  run_remote_root "systemctl is-active --quiet radiobox-pipewire.service" 2>/dev/null
}

piper_detected_audio_backend() {
  if pipewire_engine_active; then printf 'pipewire'; return; fi
  run_remote_root "if [[ -c /dev/snd/controlC0 ]]; then printf 'alsa'; else printf 'null'; fi" 2>/dev/null
}

piper_env_audio_matches() {
  local expected="$1"
  run_remote_root "grep -qx 'RADIOBOX_TTS_AUDIO_OUT=${expected}' /etc/radiobox/piper.env" 2>/dev/null
}

piper_env_listens_on_loopback() {
  run_remote_root "grep -qx 'RADIOBOX_TTS_LISTEN=127.0.0.1:${PIPER_PORT}' /etc/radiobox/piper.env" 2>/dev/null
}

piper_dev_snd_passed_to_container() {
  run_remote_root "podman inspect ${PIPER_CONTAINER_NAME} --format '{{range .HostConfig.Devices}}{{.PathOnHost}}:{{.PathInContainer}} {{end}}' | grep -q '/dev/snd'" 2>/dev/null
}

piper_pipewire_socket_mounted() {
  run_remote_root "podman inspect ${PIPER_CONTAINER_NAME} --format '{{range .Mounts}}{{.Name}} {{end}}' | grep -q 'radiobox-pipewire-socket'" 2>/dev/null
}

piper_speak_smoke() {
  local output
  local body
  local curl_seconds
  local duration_ms

  PIPER_SPEAK_LATENCY=""
  output="$(run_remote_root "curl -fsS --max-time 20 -w '\n%{time_total}' -X POST http://127.0.0.1:${PIPER_PORT}/speak -H 'content-type: application/json' -d '{\"text\":\"Radiobox TTS smoke\"}'" 2>/dev/null)" || return 1
  body="$(printf '%s\n' "$output" | sed '$d')"
  curl_seconds="$(printf '%s\n' "$output" | tail -n 1)"
  duration_ms="$(printf '%s' "$body" | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get("success") is True; v=d.get("duration_ms"); print(v if isinstance(v, int) else "")' 2>/dev/null)" || return 1

  if [[ -n "$duration_ms" ]]; then
    PIPER_SPEAK_LATENCY="${duration_ms}ms service duration"
  else
    PIPER_SPEAK_LATENCY="$(awk -v seconds="$curl_seconds" 'BEGIN { printf "%.0fms wall-clock", seconds * 1000 }')"
  fi
}

if piper_image_present; then
  probe_pass "Probe W: Piper image ref is present on the guest"
else
  probe_fail "Probe W: Piper image ref not found on guest - expected $PIPER_IMAGE_REF"
fi

if piper_service_active; then
  probe_pass "Probe X: radiobox-piper.service is active"
else
  probe_fail "Probe X: radiobox-piper.service is not active — check: $PIPER_LOG_HINT"
fi

if run_remote_root "grep -qF 'Image=${PIPER_IMAGE_REF}' /etc/containers/systemd/radiobox-piper.container" 2>/dev/null; then
  probe_pass "Probe Y: Piper Quadlet source contains the expected image ref"
else
  probe_fail "Probe Y: Piper Quadlet source does not reference the expected image ref - check: cat /etc/containers/systemd/radiobox-piper.container"
fi

if pipewire_engine_active; then
  if run_remote_root "! grep -q 'AddDevice=/dev/snd' /etc/containers/systemd/radiobox-piper.container" 2>/dev/null; then
    probe_pass "Probe Z1: Piper Quadlet omits AddDevice=/dev/snd under PipeWire (socket transport; the engine owns the card)"
  else
    probe_fail "Probe Z1: Piper Quadlet unexpectedly includes AddDevice=/dev/snd while the PipeWire engine owns /dev/snd"
  fi
elif run_remote_root "test -c /dev/snd/controlC0" 2>/dev/null; then
  if run_remote_root "grep -q 'AddDevice=/dev/snd' /etc/containers/systemd/radiobox-piper.container" 2>/dev/null; then
    probe_pass "Probe Z1: Piper Quadlet contains AddDevice=/dev/snd on audio-capable hosts"
  else
    probe_fail "Probe Z1: Piper Quadlet missing AddDevice=/dev/snd on audio-capable host — check: cat /etc/containers/systemd/radiobox-piper.container"
  fi
else
  if run_remote_root "! grep -q 'AddDevice=/dev/snd' /etc/containers/systemd/radiobox-piper.container" 2>/dev/null; then
    probe_pass "Probe Z1: Piper Quadlet omits AddDevice=/dev/snd on null-audio hosts"
  else
    probe_fail "Probe Z1: Piper Quadlet unexpectedly includes AddDevice=/dev/snd on null-audio host"
  fi
fi

if piper_health_reachable; then
  probe_pass "Probe Z2: Piper /health is reachable on guest loopback 127.0.0.1:${PIPER_PORT}"
else
  probe_fail "Probe Z2: Piper /health not reachable on guest loopback 127.0.0.1:${PIPER_PORT} — check: $PIPER_LOG_HINT"
fi

if [[ -z "${VM_HOST:-}" ]]; then
  probe_fail "Probe Z3: VM_HOST is not set; cannot verify Piper is loopback-only"
elif vm_host_is_loopback; then
  probe_pass "Probe Z3: skipped LAN exposure check because VM_HOST=${VM_HOST} is a Lima loopback forward"
elif ! guest_answers "$VM_HOST" "$ORCHESTRATOR_PORT"; then
  # Positive control — see Probe I.
  probe_fail "Probe Z3: skipped — no positive control: ${VM_HOST} does not answer on :${ORCHESTRATOR_PORT}"
elif piper_lan_unreachable; then
  probe_pass "Probe Z3: Piper /health is loopback-only and not exposed on ${VM_HOST}:${PIPER_PORT}"
else
  probe_fail "Probe Z3: Piper /health was reachable on the guest LAN at http://${VM_HOST}:${PIPER_PORT}/health"
fi

if piper_env_listens_on_loopback; then
  probe_pass "Probe Z4: Piper env binds the service to 127.0.0.1:${PIPER_PORT}"
else
  probe_fail "Probe Z4: /etc/radiobox/piper.env must contain RADIOBOX_TTS_LISTEN=127.0.0.1:${PIPER_PORT}"
fi

piper_expected_audio_out="$(piper_detected_audio_backend || true)"
if [[ -z "$piper_expected_audio_out" ]]; then
  probe_fail "Probe Z5: could not detect guest audio backend for Piper"
elif piper_env_audio_matches "$piper_expected_audio_out"; then
  probe_pass "Probe Z5: RADIOBOX_TTS_AUDIO_OUT=${piper_expected_audio_out} matches the detected guest audio backend"
else
  probe_fail "Probe Z5: expected /etc/radiobox/piper.env to set RADIOBOX_TTS_AUDIO_OUT=${piper_expected_audio_out}"
fi

if [[ "$piper_expected_audio_out" == "alsa" ]]; then
  if piper_dev_snd_passed_to_container; then
    probe_pass "Probe Z6: running Piper container has /dev/snd passthrough for ALSA playback"
  else
    probe_fail "Probe Z6: expected podman inspect ${PIPER_CONTAINER_NAME} to show /dev/snd passthrough — check: $PIPER_LOG_HINT"
  fi
elif [[ "$piper_expected_audio_out" == "pipewire" ]]; then
  if piper_pipewire_socket_mounted; then
    probe_pass "Probe Z6: running Piper container mounts the PipeWire socket volume (pw-play transport)"
  else
    probe_fail "Probe Z6: expected podman inspect ${PIPER_CONTAINER_NAME} to mount radiobox-pipewire-socket — check: $PIPER_LOG_HINT"
  fi
else
  probe_pass "Probe Z6: no ALSA backend detected; Piper null-audio validation skips audible /dev/snd playback"
fi

if piper_speak_smoke; then
  probe_pass "Probe Z7: Piper /speak smoke completed (${PIPER_SPEAK_LATENCY})"
else
  probe_fail "Probe Z7: Piper /speak smoke failed — check: $PIPER_LOG_HINT"
fi

# ── Wakeword probes ───────────────────────────────────────────────────────────

wakeword_quadlet_present() {
  run_remote_root "test -f /etc/containers/systemd/radiobox-wakeword.container" 2>/dev/null
}

wakeword_enabled_in_env() {
  [[ "$(read_remote_env_value wakeword RADIOBOX_WAKE_ENABLED || true)" == "true" ]]
}

wakeword_service_active() {
  run_remote_root "systemctl is-active --quiet radiobox-wakeword.service" 2>/dev/null
}

wakeword_container_sees_capture_device() {
  local device
  device="${RADIOBOX_WAKE_CAPTURE_DEVICE:-$(read_remote_env_value wakeword RADIOBOX_WAKE_CAPTURE_DEVICE || true)}"
  device="${device:-default}"
  if [[ "$device" == "default" ]]; then
    run_remote_root "podman exec ${WAKEWORD_CONTAINER_NAME} sh -lc 'arecord -l >/dev/null 2>&1 || [ -e /dev/snd/controlC0 ]'" 2>/dev/null
  else
    run_remote_root "podman exec ${WAKEWORD_CONTAINER_NAME} sh -lc 'arecord -L 2>/dev/null | grep -Fxq \"${device}\" || [ -e /dev/snd/controlC0 ]'" 2>/dev/null
  fi
}

wakeword_container_sees_playback_device() {
  run_remote_root "podman exec ${WAKEWORD_CONTAINER_NAME} python -c 'import sounddevice as sd; devs = sd.query_devices(); raise SystemExit(0 if any(dev[\"max_output_channels\"] > 0 for dev in devs) else 1)'" 2>/dev/null
}

orchestrator_listening_start_ready() {
  # Capture the raw body so a failure reports WHAT came back, not just that
  # the assert tripped — /listening/start has several branch-specific
  # envelope shapes (BBC pause, spotify, zone, chime) and the useful datum
  # is which one the probe actually saw.
  LISTENING_START_PAYLOAD="$(run_remote_root "curl -fsS --max-time 5 -X POST http://127.0.0.1:8080/listening/start" 2>/dev/null)" || {
    LISTENING_START_PAYLOAD="<curl failed: orchestrator unreachable or non-2xx>"
    return 1
  }
  printf '%s' "$LISTENING_START_PAYLOAD" | python3 -c '
import json, sys
d = json.load(sys.stdin)
payload = d.get("result") if isinstance(d.get("result"), dict) else d
assert isinstance(payload.get("paused"), bool)
# /listening/start has branch-specific envelopes: the BBC pause branch carries
# `state`; the living-room zone branch carries `zone` (no pause of remote-room
# content — on a null-audio from-scratch host living_room is the only usable
# sink, so this is the NORMAL shape there); the chime branch carries
# `chime_ducked`; the Spotify branch carries `source`. Any of them is a valid
# pause envelope.
assert (isinstance(payload.get("state"), str)
        or isinstance(payload.get("zone"), str)
        or isinstance(payload.get("chime_ducked"), bool)
        or payload.get("source") == "spotify")
'
}

wakeword_fixture_roundtrip_probe() {
  local fixture_path
  local status

  fixture_path="${RADIOBOX_WAKE_VERIFY_FIXTURE_PATH:-${RADIOBOX_WAKE_FIXTURE_PATH:-}}"
  fixture_path="${fixture_path:-$(read_remote_env_value wakeword RADIOBOX_WAKE_VERIFY_FIXTURE_PATH || true)}"
  fixture_path="${fixture_path:-$(read_remote_env_value wakeword RADIOBOX_WAKE_FIXTURE_PATH || true)}"
  fixture_path="${fixture_path:-/opt/radiobox/fixtures/wake-play-radio4.wav}"

  run_remote_root "test -f '$fixture_path'" || return 2
  wait_for_resolver_vpn_ready || return 1

  # ASR is mandatory on the /listen path (post `remove-voice-intent-audio-path`).
  # Fixture hosts that can't reach the configured ASR URL would 5xx from the
  # orchestrator and never reach `state=playing`. Skip in that case — `make
  # verify-pi-asr` / `make verify-vm-asr` is the live-host check for ASR
  # reachability.
  local asr_url
  asr_url="$(read_remote_env_value orchestrator RADIOBOX_ASR_URL || true)"
  # `read_remote_env_value` is verify.sh's generic env reader (any file/key);
  # `remote_asr_url` in remote.sh is the e2e scripts' one-key wrapper over the
  # same awk. Only a confirmed miss (rc 1) skips; an unreadable URL (rc 2)
  # keeps the pre-existing behaviour of running the probe, which then fails
  # loudly on its own.
  asr_reachable "$asr_url"
  [[ $? -ne 1 ]] || return 3
  best_effort_remote_stop_playback "http://127.0.0.1:3000" || true

  set +e
  run_remote_root "
set -euo pipefail
cp /etc/radiobox/wakeword.env /tmp/radiobox-wakeword.env.bak
trap 'cp /tmp/radiobox-wakeword.env.bak /etc/radiobox/wakeword.env; systemctl restart radiobox-wakeword.service >/dev/null 2>&1 || true; rm -f /tmp/radiobox-wakeword.env.bak' EXIT
cat > /etc/radiobox/wakeword.env <<'EOF'
RADIOBOX_ORCHESTRATOR_URL=http://127.0.0.1:8080
RADIOBOX_WAKE_MODEL=hey_jarvis
RADIOBOX_WAKE_CAPTURE_MS=4000
RADIOBOX_WAKE_CAPTURE_DEVICE=default
RADIOBOX_WAKE_INPUT=fixture
RADIOBOX_WAKE_FIXTURE_PATH=${fixture_path}
RADIOBOX_WAKE_ENABLED=true
# Use a production-realistic threshold in fixture mode. The canonical fixture
# is expected to be a real-voice recording that reliably clears this floor.
RADIOBOX_WAKE_CONFIDENCE=0.5
EOF
# Mark the journal position instead of deleting the journal: the rotate+vacuum
# pair this replaces wiped EVERY archived journal file on the host. Host-wide
# cursor so it serves polls over any unit.
jcur=\"\$(journalctl --show-cursor -n0 -o cat 2>/dev/null | sed -n 's/^-- cursor: //p')\"
journal_since() {
  # Falls back to a time window when the cursor is empty OR no longer seekable
  # (journald rotated/vacuumed the file behind it mid-run).
  if [ -n \"\$jcur\" ] && journalctl \"\$@\" --after-cursor=\"\$jcur\" --no-pager 2>/dev/null; then
    :
  else
    journalctl \"\$@\" --since '60 seconds ago' --no-pager
  fi
}
systemctl restart radiobox-wakeword.service
dispatch_seen=0
for _ in \$(seq 1 45); do
  if journal_since -u radiobox-wakeword.service | grep -Eq 'dispatch to .*/listen ok'; then
    dispatch_seen=1
    break
  fi
  sleep 1
done
test \"\$dispatch_seen\" = 1
curl -fsS --max-time 10 http://127.0.0.1:3000/state | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get(\"state\") == \"playing\" and d.get(\"source\") == \"tier2\"'
" 2>/dev/null
  status=$?
  set -e

  best_effort_remote_stop_playback "http://127.0.0.1:3000" || true
  set +e
  return "$status"
}

if wakeword_quadlet_present; then
  probe_pass "Probe ZW1: wakeword Quadlet source exists at /etc/containers/systemd/radiobox-wakeword.container"
else
  probe_fail "Probe ZW1: wakeword Quadlet source missing — run the canonical Ansible bootstrap flow"
fi

if wakeword_enabled_in_env; then
  if wakeword_service_active; then
    probe_pass "Probe ZW2: radiobox-wakeword.service is active when RADIOBOX_WAKE_ENABLED=true"
  else
    probe_fail "Probe ZW2: radiobox-wakeword.service is not active while RADIOBOX_WAKE_ENABLED=true — check: $WAKEWORD_LOG_HINT"
  fi
else
  probe_pass "Probe ZW2: RADIOBOX_WAKE_ENABLED is not true in /etc/radiobox/wakeword.env; active-service assertion skipped"
fi

if wakeword_container_sees_capture_device; then
  probe_pass "Probe ZW3: wakeword container can see configured ALSA capture devices"
else
  if run_remote_root "test -c /dev/snd/controlC0" 2>/dev/null; then
    probe_fail "Probe ZW3: wakeword container cannot see the configured ALSA capture device — check: $WAKEWORD_LOG_HINT"
  else
    probe_pass "Probe ZW3: skipped on null-audio host (no /dev/snd); fixture mode is the validation path"
  fi
fi

if orchestrator_listening_start_ready; then
  probe_pass "Probe ZW4: orchestrator POST /listening/start is reachable on guest loopback and returns the pause envelope"
else
  probe_fail "Probe ZW4: orchestrator POST /listening/start is unavailable or returned the wrong payload (got: ${LISTENING_START_PAYLOAD:-<none>}) — check: $ORCHESTRATOR_LOG_HINT"
fi

if run_remote_root "test -c /dev/snd/controlC0" 2>/dev/null; then
  if wakeword_container_sees_playback_device; then
    probe_pass "Probe ZW5: wakeword container can see at least one output-capable audio device for boop playback"
  else
    probe_fail "Probe ZW5: wakeword container cannot see any output-capable audio device for boop playback — check: $WAKEWORD_LOG_HINT"
  fi
else
  probe_pass "Probe ZW5: skipped on null-audio host (no /dev/snd); audible boop playback is not expected"
fi

# Probe ZW6 rewrites /etc/radiobox/wakeword.env into fixture mode and restarts
# the wakeword service (the remote script restores the file via an EXIT trap).
# Gated with Probes J/K/L behind RADIOBOX_VERIFY_INVASIVE=1.
run_wakeword_fixture_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe ZW6: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)"
    return 0
  fi

  set +e
  wakeword_fixture_roundtrip_probe
  wakeword_fixture_status=$?
  set -e
  if [[ "$wakeword_fixture_status" == "0" ]]; then
    probe_pass "Probe ZW6: fixture-mode wakeword round-trip triggered /listen and reached resolver playing state"
  elif [[ "$wakeword_fixture_status" == "2" ]]; then
    probe_fail "Probe ZW6: fixture file missing for wakeword round-trip probe; set RADIOBOX_WAKE_VERIFY_FIXTURE_PATH (or RADIOBOX_WAKE_FIXTURE_PATH) to a wake+command WAV on the guest"
  elif [[ "$wakeword_fixture_status" == "3" ]]; then
    probe_pass "Probe ZW6: skipped — RADIOBOX_ASR_URL is unreachable from this host; ASR is mandatory on /listen so the round-trip requires a live ASR backend. Validate end-to-end on a real Pi/Fusion VM via 'make verify-pi-asr' + 'make verify-vm' (or 'make verify-pi')."
  else
    probe_fail "Probe ZW6: fixture-mode wakeword round-trip failed — check: $WAKEWORD_LOG_HINT"
  fi
}

run_wakeword_fixture_probe

# ── XVF3800 firmware-rate probe ──────────────────────────────────────────────
# The xvf_audio_profile machinery (tee-16k/tee-48k/direct-48k) was collapsed to
# the single direct-48k topology in pipewire-airplay-zones §2.7 — no profile
# marker is rendered any more. The remaining useful check is that the XVF
# enumerates and runs at its committed 48 kHz firmware rate.

# Live XVF native rate. Read from /proc/asound/Array/pcm0c/sub0/hw_params —
# populated by the RUNNING wakeword capture. We deliberately do NOT
# `arecord --dump-hw-params`: the XVF capture endpoint is exclusive-open, so
# opening it while the wakeword holds it returns EBUSY. The proc file reflects
# the rate the live capture stream negotiated = the firmware native rate.
xvf_live_capture_rate() {
  run_remote_root "awk -F': ' '/^rate:/{print \$2; exit}' /proc/asound/Array/pcm0c/sub0/hw_params 2>/dev/null | grep -oE '[0-9]+' | head -1" 2>/dev/null | tr -d '\r\n'
}

if run_remote_root "lsusb -d ${XVF_USB_ID} >/dev/null 2>&1" 2>/dev/null; then
  xvf_rate="$(xvf_live_capture_rate || true)"
  if [[ -z "$xvf_rate" ]]; then
    probe_pass "Probe XVF1: skipped — XVF capture stream not currently open (no rate in /proc/asound/Array/pcm0c/sub0/hw_params); rate check needs the wakeword capture active"
  elif [[ "$xvf_rate" == "48000" ]]; then
    probe_pass "Probe XVF1: XVF firmware native rate ${xvf_rate} matches the committed ua-io48 firmware (48000)"
  else
    probe_fail "Probe XVF1: firmware rate MISMATCH — device reports ${xvf_rate} Hz but the committed topology expects 48000 Hz (ua-io48). Flash the matching firmware (deploy/scripts/xvf_flash.sh)."
  fi
else
  probe_pass "Probe XVF1: skipped — no XVF3800 (USB ${XVF_USB_ID}) on this host"
fi

# ── XVF3800 replug-recovery probe ────────────────────────────────────────────
# The XVF3800 occasionally drops off the USB bus and re-enumerates (seen live
# on the kitchen Pi 2026-07-12: three disconnects in 90 s). The PipeWire engine
# keeps its old ALSA handles and spin-loops on `front:Nc/Np: No such device` —
# playback silently dead while `pw-cli info 0` (the HealthCmd) still answers.
# Recovery mechanism: udev add-event on the XVF sound card → oneshot
# radiobox-pipewire-replug.service → engine restart (guarded to no-op when the
# engine isn't running yet, i.e. boot-time enumeration). This probe asserts the
# mechanism is installed AND behaviorally restarts the engine on a synthetic
# re-add event. Producers recover on their own: piper spawns pw-play per
# request, and the wakeword capture-stall watchdog restarts its container.
XVF_REPLUG_RULE_PATH="/etc/udev/rules.d/86-radiobox-xvf3800-replug.rules"
XVF_REPLUG_UNIT="radiobox-pipewire-replug.service"

pipewire_active_enter_monotonic() {
  run_remote_root "systemctl show radiobox-pipewire.service -p ActiveEnterTimestampMonotonic --value" 2>/dev/null | tr -d '\r\n'
}

if ! run_remote_root "lsusb -d ${XVF_USB_ID} >/dev/null 2>&1" 2>/dev/null; then
  probe_pass "Probe XVF2: skipped — no XVF3800 (USB ${XVF_USB_ID}) on this host; replug recovery is an XVF-host concern"
elif ! run_remote_root "systemctl is-active --quiet radiobox-pipewire.service" 2>/dev/null; then
  probe_fail "Probe XVF2: radiobox-pipewire.service is not active; replug-recovery probe needs the engine running"
else
  xvf2_installed=true
  if ! run_remote_root "grep -q '${XVF_REPLUG_UNIT}' '${XVF_REPLUG_RULE_PATH}'" 2>/dev/null; then
    probe_fail "Probe XVF2: udev replug rule ${XVF_REPLUG_RULE_PATH} is missing or does not reference ${XVF_REPLUG_UNIT}"
    xvf2_installed=false
  fi
  if ! run_remote_root "systemctl cat ${XVF_REPLUG_UNIT} >/dev/null 2>&1" 2>/dev/null; then
    probe_fail "Probe XVF2: ${XVF_REPLUG_UNIT} oneshot unit is not installed"
    xvf2_installed=false
  fi

  if [[ "$xvf2_installed" == true ]]; then
    xvf2_ts_before="$(pipewire_active_enter_monotonic)"
    # Re-fire the add event for the XVF card only (readlink /proc/asound/Array
    # → cardN), exercising rule → oneshot → restart exactly as a real replug
    # (whose remove+add also lands on the add rule) would.
    if run_remote_root "udevadm trigger --action=add /sys/class/sound/\$(readlink /proc/asound/Array)" 2>/dev/null; then
      xvf2_restarted=false
      for _ in $(seq 1 15); do
        sleep 2
        xvf2_ts_after="$(pipewire_active_enter_monotonic)"
        if [[ -n "$xvf2_ts_after" && "$xvf2_ts_after" != "$xvf2_ts_before" ]] && \
           run_remote_root "systemctl is-active --quiet radiobox-pipewire.service" 2>/dev/null; then
          xvf2_restarted=true
          break
        fi
      done
      if [[ "$xvf2_restarted" == true ]]; then
        probe_pass "Probe XVF2: synthetic XVF re-add event restarted the PipeWire engine and it settled active again"
      else
        probe_fail "Probe XVF2: PipeWire engine did not restart within 30s of a synthetic XVF re-add event — replug recovery is not wired (check 'udevadm test' on the card and 'journalctl -u ${XVF_REPLUG_UNIT}')"
      fi
    else
      probe_fail "Probe XVF2: failed to fire a synthetic udev add event for the XVF card"
    fi
  fi
fi

# ── XVF3800 PCM-baseline restore probe ───────────────────────────────────────
# The XVF firmware resets its PCM playback level (numids 5/6) to the UAC
# default (~37, L/R-asymmetric) at the TAIL of every USB enumeration — after
# every synchronous udev restorer has run (proven on hardware 2026-06-06,
# .scratch/archive/xvf3800-pcm-resets-on-usb-enum/). Fix: the same udev add rule as
# XVF2 fires radiobox-xvf3800-pcm-restore.service, a oneshot that re-applies
# the baseline every 2 s for ~12 s so the last write lands after the late
# reset. A synthetic `udevadm trigger --action=add` does NOT reproduce the
# firmware's late reset — only a real replug does — so this probe asserts the
# MECHANISM (knock numid 5 off baseline, fire the add event, assert both
# numids return to baseline); the firmware race itself needs a physical
# replug as final validation.
XVF_PCM_RESTORE_UNIT="radiobox-xvf3800-pcm-restore.service"

xvf_pcm_value() { # $1 = numid
  # Anchor on ': values=' — the '; type=INTEGER,...,values=N,...' metadata
  # line also contains 'values=' (the channel count), so an unanchored match
  # reads the wrong line.
  run_remote_root "amixer -c Array cget numid=$1" 2>/dev/null \
    | grep -oE ': values=[0-9]+' | grep -oE '[0-9]+' | head -1
}

if ! run_remote_root "lsusb -d ${XVF_USB_ID} >/dev/null 2>&1" 2>/dev/null; then
  probe_pass "Probe XVF3: skipped — no XVF3800 (USB ${XVF_USB_ID}) on this host; PCM-baseline restore is an XVF-host concern"
else
  # The targets are whatever Ansible templated into the installed oneshot —
  # parse them from the unit so the probe never drifts from deployed values.
  # numid 5 = the volume baseline; numid 6 = the DAC/line-out gain (NOT a
  # volume knob — it attenuates the whole audible chain; found 2026-07-12).
  xvf3_baseline="$(run_remote_root "systemctl cat ${XVF_PCM_RESTORE_UNIT} 2>/dev/null | grep -oE 'numid=5 [0-9]+' | head -1 | grep -oE '[0-9]+\$'" 2>/dev/null | tr -d '\r\n')"
  xvf3_out_gain="$(run_remote_root "systemctl cat ${XVF_PCM_RESTORE_UNIT} 2>/dev/null | grep -oE 'numid=6 [0-9]+' | head -1 | grep -oE '[0-9]+\$'" 2>/dev/null | tr -d '\r\n')"
  if [[ -z "$xvf3_baseline" || -z "$xvf3_out_gain" ]]; then
    probe_fail "Probe XVF3: ${XVF_PCM_RESTORE_UNIT} oneshot is not installed (or lacks the 'numid=5 <baseline>' / 'numid=6 <out-gain>' applies) — the PCM level silently resets to the UAC default on every XVF re-enumeration"
  elif (( xvf3_out_gain != 60 )); then
    probe_fail "Probe XVF3: ${XVF_PCM_RESTORE_UNIT} restores numid 6 to ${xvf3_out_gain}, not 60 — numid 6 is the DAC/line-out path gain, not a volume knob; below 60 it attenuates the entire audible chain under every volume control (2026-07-12 incident)"
  elif ! run_remote_root "grep -q '${XVF_PCM_RESTORE_UNIT}' '${XVF_REPLUG_RULE_PATH}'" 2>/dev/null; then
    probe_fail "Probe XVF3: udev rule ${XVF_REPLUG_RULE_PATH} does not fire ${XVF_PCM_RESTORE_UNIT}"
  else
    # Writer consistency: the pipewire container entrypoint ALSO sets this
    # control on every engine start (amixer sset PCM <pct>%), including the
    # restart the replug oneshot triggers — with a mismatched percent it
    # clobbers the baseline right after the retry loop restores it (caught by
    # the 2026-07-12 physical replug: entrypoint 100% reset numid 5 to 60
    # after the oneshot had restored 42).
    xvf3_pct="$(run_remote_root "grep -oE 'RADIOBOX_XVF_PCM_LEVEL=[0-9]+' /etc/containers/systemd/radiobox-pipewire.container 2>/dev/null" 2>/dev/null | grep -oE '[0-9]+' | head -1)"
    if [[ -n "$xvf3_pct" ]]; then
      xvf3_pct_steps=$(( (xvf3_pct * 60 + 50) / 100 ))
      if (( xvf3_pct_steps != xvf3_baseline )); then
        probe_fail "Probe XVF3: pipewire entrypoint PCM level (${xvf3_pct}% = ${xvf3_pct_steps} steps) disagrees with the ${XVF_PCM_RESTORE_UNIT} baseline (${xvf3_baseline} steps) — every engine restart will clobber the baseline; derive pipewire_xvf_pcm_level from xvf3800_init_pcm_baseline in host_vars"
      fi
    fi
    if (( xvf3_baseline >= 10 )); then xvf3_decoy=$(( xvf3_baseline - 10 )); else xvf3_decoy=$(( xvf3_baseline + 10 )); fi
    if run_remote_root "amixer -c Array cset numid=5 ${xvf3_decoy} >/dev/null && udevadm trigger --action=add /sys/class/sound/\$(readlink /proc/asound/Array)" 2>/dev/null; then
      xvf3_restored=false
      # Oneshot loop runs ~12 s; allow up to 30 s for udev + unit dispatch.
      for _ in $(seq 1 10); do
        sleep 3
        xvf3_v5="$(xvf_pcm_value 5 | tr -d '\r\n')"
        xvf3_v6="$(xvf_pcm_value 6 | tr -d '\r\n')"
        if [[ "$xvf3_v5" == "$xvf3_baseline" && "$xvf3_v6" == "$xvf3_out_gain" ]]; then
          xvf3_restored=true
          break
        fi
      done
      if [[ "$xvf3_restored" == true ]]; then
        probe_pass "Probe XVF3: synthetic XVF re-add event restored the PCM baseline (numid 5 → ${xvf3_baseline}) and line-out gain (numid 6 → ${xvf3_out_gain}) via ${XVF_PCM_RESTORE_UNIT}"
      else
        # Don't leave the box at the decoy level.
        run_remote_root "amixer -c Array cset numid=5 ${xvf3_baseline} >/dev/null; amixer -c Array cset numid=6 ${xvf3_out_gain} >/dev/null" 2>/dev/null || true
        probe_fail "Probe XVF3: PCM did not return to numid5=${xvf3_baseline}/numid6=${xvf3_out_gain} within 30s of a synthetic XVF re-add event (numid5=${xvf3_v5:-?} numid6=${xvf3_v6:-?}) — check 'journalctl -u ${XVF_PCM_RESTORE_UNIT}' and 'udevadm test' on the card"
      fi
    else
      probe_fail "Probe XVF3: failed to set a decoy PCM level or fire a synthetic udev add event for the XVF card"
    fi
  fi
fi

if (( failures > 0 )); then
  die "$failures verification probe(s) failed. See individual FAIL lines above."
fi

log "All verification probes passed."
