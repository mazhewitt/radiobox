#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ENV_FILE="$REPO_ROOT/resolver/.env"

source "$REPO_ROOT/deploy/lib/remote.sh"

failures=0
PRIMARY_COUNTRY_ENDPOINT="https://ifconfig.co/country-iso"
FALLBACK_COUNTRY_ENDPOINT="https://ipinfo.io/country"
GLUETUN_CONTAINER_NAME="radiobox-gluetun"
CHROMIUM_CONTAINER_NAME="radiobox-bbc-chromium"
RESOLVER_CONTAINER_NAME="radiobox-resolver"
ORCHESTRATOR_CONTAINER_NAME="radiobox-orchestrator"
ORCHESTRATOR_LOG_HINT="For orchestrator-specific failures inspect 'journalctl -u radiobox-orchestrator.service -n 50 --no-pager' and 'podman logs radiobox-orchestrator'."
GLUETUN_IMAGE_REF="localhost/radiobox-gluetun:v3.41.1"
CHROMIUM_LOG_HINT="For Chromium-specific failures inspect 'journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager' and 'podman logs radiobox-bbc-chromium'."
RESOLVER_LOG_HINT="For resolver-specific failures inspect 'journalctl -u radiobox-resolver.service -n 50 --no-pager' and 'podman logs radiobox-resolver'."
GLUETUN_WARMUP_WINDOW_SECONDS=60
GLUETUN_WARMUP_BACKOFF_SECONDS=5

load_vm_target() {
  VM_PROVIDER="$(read_env_value "$ENV_FILE" VM_PROVIDER || true)"
  VM_INSTANCE_NAME="$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)"
  VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
  VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
  VM_DEPLOY_PATH="$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)"

  resolve_vm_provider

  CHROMIUM_IMAGE_TAG="$(read_env_value "$ENV_FILE" CHROMIUM_IMAGE_TAG || true)"
  RESOLVER_IMAGE_TAG="$(read_env_value "$ENV_FILE" RESOLVER_IMAGE_TAG || true)"
  CHROMIUM_IMAGE_TAG="${CHROMIUM_IMAGE_TAG:-debian-trixie-$(date +%Y%m%d)}"
  RESOLVER_IMAGE_TAG="${RESOLVER_IMAGE_TAG:-debian-trixie-$(date +%Y%m%d)}"
  CHROMIUM_IMAGE_REF="localhost/radiobox-bbc-chromium:${CHROMIUM_IMAGE_TAG}"
  RESOLVER_IMAGE_REF="localhost/radiobox-resolver:${RESOLVER_IMAGE_TAG}"
  ORCHESTRATOR_IMAGE_TAG="$(read_env_value "$ENV_FILE" ORCHESTRATOR_IMAGE_TAG || true)"
  ORCHESTRATOR_IMAGE_TAG="${ORCHESTRATOR_IMAGE_TAG:-debian-bookworm-$(date +%Y%m%d)}"
  ORCHESTRATOR_IMAGE_REF="localhost/radiobox-orchestrator:${ORCHESTRATOR_IMAGE_TAG}"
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
  run_remote_root "systemctl is-active --quiet radiobox-gluetun.service && podman logs ${GLUETUN_CONTAINER_NAME} 2>&1 | grep -qF '[ip getter] Public IP address is'" 2>/dev/null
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
  if ! run_remote_root "podman logs ${GLUETUN_CONTAINER_NAME} 2>&1 | grep -qF '[ip getter] Public IP address is'"; then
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
  run_remote_root "grep -qF 'Image=${GLUETUN_IMAGE_REF}' /etc/containers/systemd/radiobox-gluetun.container && grep -qF 'Image=${CHROMIUM_IMAGE_REF}' /etc/containers/systemd/radiobox-bbc-chromium.container && grep -qF 'Image=${RESOLVER_IMAGE_REF}' /etc/containers/systemd/radiobox-resolver.container && grep -qF 'Image=${ORCHESTRATOR_IMAGE_REF}' /etc/containers/systemd/radiobox-orchestrator.container" 2>/dev/null
}

orchestrator_health_reachable() {
  curl -fsSL --max-time 10 "http://${VM_HOST}:8080/health" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); resolver=d.get('resolver') or d.get('resolver') or {}; assert isinstance(d.get('orchestrator',{}).get('running'),bool) and isinstance(d.get('ollama',{}).get('reachable'),bool) and isinstance(resolver.get('reachable'),bool)" 2>/dev/null
}

orchestrator_network_mode_is_host() {
  [[ "$(run_remote_root "podman inspect ${ORCHESTRATOR_CONTAINER_NAME} --format '{{.HostConfig.NetworkMode}}'" 2>/dev/null || true)" == "host" ]]
}

quadlet_generator_visible() {
  local unit_name="$1"
  run_remote_root "systemctl cat '${unit_name}' | grep -q '/run/systemd/generator/${unit_name}'" 2>/dev/null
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
  run_remote_root "curl -fsSL --max-time 10 http://127.0.0.1:3000/health" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); assert isinstance(d.get('resolver',{}).get('running'),bool) and isinstance(d.get('vpn',{}).get('connected'),bool) and isinstance(d.get('browser',{}).get('running'),bool)"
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

  for _ in $(seq 1 15); do
    if payload="$(run_remote_root "curl -fsS --max-time 10 -X POST http://127.0.0.1:3000/resolve -H 'content-type: application/json' -d '{\"kind\":\"live_radio\",\"name\":\"radio4\"}'" 2>/dev/null)"; then
      if printf '%s' "$payload" | python3 -c "import re,sys,json; d=json.load(sys.stdin); assert d.get('tier') == 'tier2'; url=d.get('stream_url') or ''; assert re.search(r'/bbc_radio_fourfm\\.mpd$', url)" 2>/dev/null; then
        return 0
      fi
    fi
    sleep 2
  done

  return 1
}

if [[ ! -f "$ENV_FILE" ]]; then
  die "$ENV_FILE not found. Reuse the same VM target env file as deploy/vm/deploy_vm.py."
fi

load_vm_target

if quadlet_sources_are_canonical; then
  probe_pass "Probe M: Quadlet sources are present with the expected Gluetun, Chromium, resolver, and orchestrator image refs"
else
  probe_fail "Probe M: expected canonical Quadlet sources with substituted image refs under /etc/containers/systemd"
fi

if quadlet_generator_visible radiobox-gluetun.service && quadlet_generator_visible radiobox-bbc-chromium.service && quadlet_generator_visible radiobox-resolver.service && quadlet_generator_visible radiobox-orchestrator.service; then
  probe_pass "Probe N: Gluetun, Chromium, resolver, and orchestrator units resolve to Quadlet generator output"
else
  probe_fail "Probe N: expected systemctl cat for all four units to reference /run/systemd/generator"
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

if [[ "$VM_PROVIDER" == "lima" ]]; then
  if lima_audio_backend_ready; then
    probe_pass "Probe P0: Lima guest exposes a local ALSA playback backend (/dev/snd + aplay -l)"
  else
    probe_fail "Probe P0: Lima guest is missing the local ALSA playback prerequisite (/dev/snd/controlC0 or aplay -l). Check the qemu kernel/audio setup before attempting VM-side playback."
  fi

  if lima_container_audio_backend_ready; then
    probe_pass "Probe P1: throwaway container can access host ALSA backend via /dev/snd and run aplay -l"
  else
    probe_fail "Probe P1: container-level ALSA passthrough check failed (podman --device /dev/snd + aplay -l). Ensure container device passthrough and package install path are working."
  fi
fi

if resolver_health_reachable; then
  probe_pass "Probe P: resolver /health is reachable on guest root loopback with expected shape"
else
  probe_fail "Probe P: resolver /health was not reachable at http://127.0.0.1:3000 on the guest"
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

  if run_remote_root "podman exec ${RESOLVER_CONTAINER_NAME} command -v mpv" >/dev/null 2>&1; then
    probe_pass "Probe S7: mpv binary is present in the resolver container"
  else
    probe_fail "Probe S7: mpv not found in resolver container — check: $RESOLVER_LOG_HINT"
  fi

  if run_remote_root "grep -q 'AddDevice=/dev/snd' /etc/containers/systemd/radiobox-resolver.container" 2>/dev/null; then
    probe_pass "Probe S8: resolver Quadlet contains AddDevice=/dev/snd"
  else
    probe_fail "Probe S8: resolver Quadlet missing AddDevice=/dev/snd — check: cat /etc/containers/systemd/radiobox-resolver.container"
  fi

  if resolver_live_radio_smoke; then
    probe_pass "Probe R2: POST /resolve live_radio smoke returns tier2 with deterministic DASH URL"
  else
    probe_fail "Probe R2: resolver /resolve smoke failed (if this is a VPN readiness issue, ensure the VM tunnel is connected to UK) — check: $RESOLVER_LOG_HINT"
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
elif orchestrator_health_reachable; then
  probe_pass "Probe T: orchestrator /health is reachable at http://${VM_HOST}:8080/health with correct shape"
else
  probe_fail "Probe T: orchestrator /health was not reachable or had an unexpected body at http://${VM_HOST}:8080/health — check: $ORCHESTRATOR_LOG_HINT"
fi

if orchestrator_network_mode_is_host; then
  probe_pass "Probe U: orchestrator container is running with host networking"
else
  probe_fail "Probe U: expected radiobox-orchestrator network mode to be host"
fi

if run_remote_root "grep -qF 'Image=${ORCHESTRATOR_IMAGE_REF}' /etc/containers/systemd/radiobox-orchestrator.container" 2>/dev/null; then
  probe_pass "Probe V: orchestrator Quadlet source contains the expected image ref ${ORCHESTRATOR_IMAGE_REF}"
else
  probe_fail "Probe V: orchestrator Quadlet source does not reference the expected image ref ${ORCHESTRATOR_IMAGE_REF}"
fi

if (( failures > 0 )); then
  die "$failures verification probe(s) failed. See individual FAIL lines above."
fi

log "All verification probes passed."