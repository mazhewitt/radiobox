#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

source "$REPO_ROOT/deploy/lib/remote.sh"
# shellcheck source=deploy/lib/wakeword_env.sh
source "$REPO_ROOT/deploy/lib/wakeword_env.sh"
# shellcheck source=deploy/lib/pipewire_stall.sh
source "$REPO_ROOT/deploy/lib/pipewire_stall.sh"

failures=0
GLUETUN_CONTAINER_NAME="radiobox-gluetun"
CHROMIUM_CONTAINER_NAME="radiobox-bbc-chromium"
ORCHESTRATOR_LOG_HINT="For orchestrator-specific failures inspect 'journalctl -u radiobox-orchestrator.service -n 50 --no-pager' and 'podman logs radiobox-orchestrator'."
CHROMIUM_LOG_HINT="For Chromium-specific failures inspect 'journalctl -u radiobox-bbc-chromium.service -n 50 --no-pager' and 'podman logs radiobox-bbc-chromium'."
RESOLVER_LOG_HINT="For resolver-specific failures inspect 'journalctl -u radiobox-resolver.service -n 50 --no-pager' and 'podman logs radiobox-resolver'."
PIPER_LOG_HINT="For Piper-specific failures inspect 'journalctl -u radiobox-piper.service -n 50 --no-pager' and 'podman logs radiobox-piper'."
WAKEWORD_LOG_HINT="For wakeword-specific failures inspect 'journalctl -u radiobox-wakeword.service -n 80 --no-pager' and 'podman logs radiobox-wakeword'."
PIPER_PORT="8091"
ORCHESTRATOR_PORT="8080"

load_vm_target() {
  load_vm_target_from_env
}

read_remote_env_value() {
  local env_name="$1"
  local key="$2"

  run_remote_root "awk -F= -v key='$key' '\$1 == key { sub(/^[^=]*=/, \"\", \$0); print \$0; exit }' /etc/radiobox/${env_name}.env" 2>/dev/null | tr -d '\r\n'
}

probe_pass() {
  printf 'PASS %s\n' "$1"
}

probe_fail() {
  printf 'FAIL %s\n' "$1"
  failures=$((failures + 1))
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

gluetun_bind_matches_live_namespace() {
  run_remote_root "set -euo pipefail; container_pid=\$(podman inspect -f '{{.State.Pid}}' ${GLUETUN_CONTAINER_NAME}); bind_inode=\$(stat -Lc '%i' /var/run/netns/bbc); target_inode=\$(stat -Lc '%i' /proc/\$container_pid/ns/net); [[ \"\$bind_inode\" == \"\$target_inode\" ]]" 2>/dev/null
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

chromium_container_count() {
  local count

  count="$(run_remote_root "podman ps -a --filter name=${CHROMIUM_CONTAINER_NAME} --format '{{.Names}}' | grep -cx '^${CHROMIUM_CONTAINER_NAME}$' || true" 2>/dev/null)"
  printf '%s\n' "${count:-0}"
}

orchestrator_health_reachable() {
  curl -fsSL --max-time 10 "http://${VM_HOST}:8080/health" 2>/dev/null | python3 -c "import sys,json; d=json.load(sys.stdin); resolver=d.get('resolver') or {}; tts=d.get('tts') or {}; assert isinstance(d.get('orchestrator',{}).get('running'),bool) and isinstance(d.get('ollama',{}).get('reachable'),bool) and isinstance(resolver.get('reachable'),bool) and isinstance(tts.get('reachable'),bool) and isinstance(tts.get('base_url'),str) and isinstance(tts.get('last_check'),str) and isinstance(tts.get('enabled'),bool)" 2>/dev/null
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
  die "No deployment target configured. Set VM_HOST/VM_USER[/VM_PORT] for SSH."
fi

load_vm_target

# Unit list, health URLs, ports and XVF USB id rendered from group_vars
# (env_rendering → verify-manifest.env). No fallback: absent = not deployed.
if ! load_verify_manifest; then
  exit 1
fi

# State checks (Quadlet sources and generator output, unit activity, health
# shapes, netns topology, rendered env, container config, XVF install) live in
# the verification role (roles/verification/tasks/main.yml), which runs them
# before calling this script. This script holds the behaviour probes plus the
# checks that must run from the control machine (I, Z3, the LAN half of T).

# Not a probe: the bbc namespace itself is asserted by the role. A, C and R3
# only need to know whether they can run.
namespace_present=false
if run_remote_root "ip netns list | grep -q '^bbc\\b'"; then
  namespace_present=true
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

if [[ -z "${VM_HOST:-}" ]]; then
  probe_fail "Probe I: VM_HOST is not set; cannot verify that CDP stays loopback-only"
elif ! guest_answers "$VM_HOST" "$ORCHESTRATOR_PORT"; then
  # Positive control: a stale VM_HOST makes every "port is NOT exposed"
  # assertion true for free. Untestable, so it must not read green.
  probe_fail "Probe I: skipped — no positive control: ${VM_HOST} does not answer on :${ORCHESTRATOR_PORT}"
elif curl -fsSL --max-time 5 "http://${VM_HOST}:${BBC_CDP_PORT}/json/version" >/dev/null 2>&1; then
  probe_fail "Probe I: CDP was reachable from the LAN at http://${VM_HOST}:${BBC_CDP_PORT}/json/version"
else
  probe_pass "Probe I: CDP is not exposed on the guest LAN address"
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

# S9 starts Radio 4 playing and S11 pauses/stops it: audible on a household
# box, so a bare `make verify-pi` / `verify-vm` leaves both out (⚑1b, 11-C).
run_play_smoke_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe S9: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); POST /play starts playback"
    return 0
  fi

  # S9: POST /play smoke — returns 200 with state field, no stream_url
  local resolver_play_smoke_ok=false
  local resolver_play_smoke_payload=""
  local resolver_play_smoke_reason="no response from POST /play"
  local resolver_play_smoke_err=""
  for _ in $(seq 1 15); do
    if resolver_play_smoke_payload="$(run_remote_root "curl -fsS --max-time 15 -X POST http://127.0.0.1:3000/play -H 'content-type: application/json' -d '{\"kind\":\"live_radio\",\"name\":\"radio4\"}'" 2>/dev/null)"; then
      if resolver_play_smoke_err="$(printf '%s' "$resolver_play_smoke_payload" | python3 -c "
import sys, json
d = json.load(sys.stdin)
assert 'state' in d, 'missing state'
assert 'stream_url' not in d, 'stream_url should not be in response'
assert d.get('state') in ('playing', 'loading', 'error'), f'unexpected state: {d[\"state\"]}'
" 2>&1 >/dev/null)"; then
        resolver_play_smoke_ok=true
        break
      fi
      # Keep the assertion text (e.g. "stream_url should not be in response")
      # so the failure names the regression, not just "smoke failed".
      resolver_play_smoke_reason="$(printf '%s\n' "$resolver_play_smoke_err" | tail -n 1)"
    fi
    sleep 2
  done

  if [[ "$resolver_play_smoke_ok" == true ]]; then
    probe_pass "Probe S9: POST /play live_radio smoke returns 200 with state and no stream_url"
  else
    probe_fail "Probe S9: POST /play smoke failed: ${resolver_play_smoke_reason} — check: $RESOLVER_LOG_HINT"
  fi
}

run_pause_stop_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe S11: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); POST /pause and /stop change playback"
    return 0
  fi

  # S11: pause then state, stop then idle
  local resolver_pause_stop_ok=false
  local stop_state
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
}

run_play_smoke_probe
run_pause_stop_probe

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

  if run_remote_root "systemctl reset-failed radiobox-gluetun.service radiobox-bbc-netns.service radiobox-bbc-chromium.service >/dev/null 2>&1 || true; systemctl restart radiobox-gluetun"; then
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

# ⚑5: settle the resolver's VPN view after the (possibly no-op) restart.
# Informational only — it never fails verification.
if ! wait_for_resolver_vpn_ready; then
  echo "WARN: resolver /health did not report vpn.connected=true with detected_country=GB within 120 s; continuing (the egress probes A/R2/R3 carry the verdict)" >&2
fi

if (( failures > 0 )); then
  echo "NOTE: $failures probe(s) failed above; continuing with orchestrator probes before reporting final result." >&2
fi

if [[ -z "${VM_HOST:-}" ]]; then
  probe_fail "Probe T: VM_HOST is not set; cannot verify orchestrator /health LAN reachability"
elif orchestrator_health_reachable; then
  probe_pass "Probe T: orchestrator /health is reachable at http://${VM_HOST}:8080/health with resolver and TTS dependency objects"
else
  probe_fail "Probe T: orchestrator /health was not reachable or was missing resolver/TTS dependency fields at http://${VM_HOST}:8080/health — check: $ORCHESTRATOR_LOG_HINT"
fi

# ── Piper TTS probes ──────────────────────────────────────────────────────────

piper_lan_unreachable() {
  [[ -n "${VM_HOST:-}" ]] && ! curl -fsSL --max-time 5 "http://${VM_HOST}:${PIPER_PORT}/health" >/dev/null 2>&1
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

if [[ -z "${VM_HOST:-}" ]]; then
  probe_fail "Probe Z3: VM_HOST is not set; cannot verify Piper is loopback-only"
elif ! guest_answers "$VM_HOST" "$ORCHESTRATOR_PORT"; then
  # Positive control — see Probe I.
  probe_fail "Probe Z3: skipped — no positive control: ${VM_HOST} does not answer on :${ORCHESTRATOR_PORT}"
elif piper_lan_unreachable; then
  probe_pass "Probe Z3: Piper /health is loopback-only and not exposed on ${VM_HOST}:${PIPER_PORT}"
else
  probe_fail "Probe Z3: Piper /health was reachable on the guest LAN at http://${VM_HOST}:${PIPER_PORT}/health"
fi

# Probe PW0: silent pw-play pre-probe, read-only and so non-invasive too. A
# wedged PipeWire engine is named once (diagnostics captured, nothing
# restarted) and Z7/ZW6 skip instead of adding code-looking reds
# (.scratch/vm-test-suite-gaps/03).
pipewire_stall_preprobe

# Z7 speaks aloud through the room speaker (⚑1b, 11-C).
run_piper_speak_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe Z7: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); /speak plays audio aloud"
    return 0
  fi
  pipewire_stall_skip Z7 && return 0

  if ! piper_speak_smoke; then
    probe_fail "Probe Z7: Piper /speak smoke failed — check: $PIPER_LOG_HINT"
  elif [[ "$(read_remote_env_value piper RADIOBOX_TTS_AUDIO_OUT || true)" == "null" ]]; then
    # Null-audio guest: synthesis + null playback is the whole smoke.
    probe_pass "Probe Z7: Piper /speak smoke completed (${PIPER_SPEAK_LATENCY}); audible validation was skipped because no ALSA backend is present (RADIOBOX_TTS_AUDIO_OUT=null)"
  else
    probe_pass "Probe Z7: Piper /speak smoke completed (${PIPER_SPEAK_LATENCY})"
  fi
}

run_piper_speak_probe

# ── Wakeword probes ───────────────────────────────────────────────────────────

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

  # Remote stderr is noise except the swap helper's loud `✗` lines (failed
  # snapshot/restore, env still in fixture mode): keep those for ZW6's
  # failure message (.scratch/vm-test-suite-gaps/02); stdout passes through.
  local remote_err
  WAKEWORD_FIXTURE_ENV_ERR=""
  set +e
  { remote_err="$(run_remote_root "
set -euo pipefail
$(declare -f with_fixture_wakeword_env _wakeword_fixture_env_restore)
# Runs with wakeword.env in fixture mode; the helper restores it on exit
# (deploy/lib/wakeword_env.sh, .scratch/vm-test-suite-gaps/02).
wake_fixture_body() {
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
}
with_fixture_wakeword_env verify-zw6 wake_fixture_body <<'EOF'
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
" 2>&1 1>&3 3>&-)"; } 3>&1
  status=$?
  WAKEWORD_FIXTURE_ENV_ERR="$(printf '%s\n' "$remote_err" | grep '✗' | paste -sd ' ' - || true)"
  set -e

  best_effort_remote_stop_playback "http://127.0.0.1:3000" || true
  set +e
  return "$status"
}

# Named pre-check before the ZW probes (.scratch/vm-test-suite-gaps/02): a run
# that leaked wakeword.env in fixture mode otherwise surfaces as unrelated ZW
# failures. Read-only: it only reads the env and reports. When it fires, the
# invasive ZW probes are skipped (a bare run still reports them as skipped
# passes) so the one named failure is the whole story. The verification role
# runs the same check first (it owns the wakeword state checks, 11-C).
WAKEWORD_ENV_IN_FIXTURE=0
run_wakeword_env_fixture_precheck() {
  local wake_input
  wake_input="$(read_remote_env_value wakeword RADIOBOX_WAKE_INPUT || true)"
  if [[ "$wake_input" == "fixture" ]]; then
    WAKEWORD_ENV_IN_FIXTURE=1
    probe_fail "wakeword.env in fixture mode (leaked from an earlier run; ZW probes skipped) — run make deploy-vm"
  fi
}

run_wakeword_env_fixture_precheck

# ZW4 pauses (or ducks) whatever is playing, exactly as a wake does (⚑1b, 11-C).
run_listening_start_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe ZW4: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); POST /listening/start pauses or ducks playback"
    return 0
  fi
  [[ "$WAKEWORD_ENV_IN_FIXTURE" == "1" ]] && return 0

  if orchestrator_listening_start_ready; then
    probe_pass "Probe ZW4: orchestrator POST /listening/start is reachable on guest loopback and returns the pause envelope"
  else
    probe_fail "Probe ZW4: orchestrator POST /listening/start is unavailable or returned the wrong payload (got: ${LISTENING_START_PAYLOAD:-<none>}) — check: $ORCHESTRATOR_LOG_HINT"
  fi
}

run_listening_start_probe

# Probe ZW6 rewrites /etc/radiobox/wakeword.env into fixture mode and restarts
# the wakeword service (the remote script restores the file via an EXIT trap).
# Gated with Probes J/K/L behind RADIOBOX_VERIFY_INVASIVE=1.
run_wakeword_fixture_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe ZW6: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)"
    return 0
  fi
  pipewire_stall_skip ZW6 && return 0
  [[ "$WAKEWORD_ENV_IN_FIXTURE" == "1" ]] && return 0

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
  elif [[ -n "${WAKEWORD_FIXTURE_ENV_ERR:-}" ]]; then
    probe_fail "Probe ZW6: wakeword.env fixture swap failed — ${WAKEWORD_FIXTURE_ENV_ERR}"
  else
    probe_fail "Probe ZW6: fixture-mode wakeword round-trip failed — check: $WAKEWORD_LOG_HINT"
  fi
}

run_wakeword_fixture_probe

# ── XVF3800 replug-recovery probe ────────────────────────────────────────────
# The XVF3800 occasionally drops off the USB bus and re-enumerates (seen live
# on the kitchen Pi 2026-07-12: three disconnects in 90 s). The PipeWire engine
# keeps its old ALSA handles and spin-loops on `front:Nc/Np: No such device` —
# playback silently dead while `pw-cli info 0` (the HealthCmd) still answers.
# Recovery mechanism: udev add-event on the XVF sound card → oneshot
# radiobox-pipewire-replug.service → engine restart (guarded to no-op when the
# engine isn't running yet, i.e. boot-time enumeration). The verification role
# asserts the mechanism is INSTALLED (and the firmware rate); this probe proves
# it behaviorally restarts the engine on a synthetic re-add event — a unit
# restart, so it is invasive-only (⚑1b, 11-C). Producers recover on their own:
# piper spawns pw-play per request, and the wakeword capture-stall watchdog
# restarts its container.
XVF_REPLUG_UNIT="radiobox-pipewire-replug.service"
XVF_PCM_RESTORE_UNIT="radiobox-xvf3800-pcm-restore.service"

xvf_present() {
  run_remote_root "lsusb -d ${XVF_USB_ID} >/dev/null 2>&1" 2>/dev/null
}

pipewire_active_enter_monotonic() {
  run_remote_root "systemctl show radiobox-pipewire.service -p ActiveEnterTimestampMonotonic --value" 2>/dev/null | tr -d '\r\n'
}

run_xvf_replug_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe XVF2: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); the synthetic re-add event restarts radiobox-pipewire"
    return 0
  fi

  if ! xvf_present; then
    probe_pass "Probe XVF2: skipped — no XVF3800 (USB ${XVF_USB_ID}) on this host; replug recovery is an XVF-host concern"
    return 0
  fi
  if ! run_remote_root "systemctl is-active --quiet radiobox-pipewire.service" 2>/dev/null; then
    probe_fail "Probe XVF2: radiobox-pipewire.service is not active; replug-recovery probe needs the engine running"
    return 0
  fi

  local xvf2_ts_before xvf2_ts_after xvf2_restarted=false
  xvf2_ts_before="$(pipewire_active_enter_monotonic)"
  # Re-fire the add event for the XVF card only (readlink /proc/asound/Array
  # → cardN), exercising rule → oneshot → restart exactly as a real replug
  # (whose remove+add also lands on the add rule) would.
  if run_remote_root "udevadm trigger --action=add /sys/class/sound/\$(readlink /proc/asound/Array)" 2>/dev/null; then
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
}

run_xvf_replug_probe

# ── XVF3800 PCM-baseline restore probe ───────────────────────────────────────
# The XVF firmware resets its PCM playback level (numids 5/6) to the UAC
# default (~37, L/R-asymmetric) at the TAIL of every USB enumeration — after
# every synchronous udev restorer has run (proven on hardware 2026-06-06,
# .scratch/archive/xvf3800-pcm-resets-on-usb-enum/). Fix: the same udev add rule as
# XVF2 fires radiobox-xvf3800-pcm-restore.service, a oneshot that re-applies
# the baseline every 2 s for ~12 s so the last write lands after the late
# reset. The verification role asserts the restore unit, its targets (numid 6
# = 60), the rule wiring and the entrypoint-percent agreement. A synthetic
# `udevadm trigger --action=add` does NOT reproduce the firmware's late reset —
# only a real replug does — so this probe asserts the MECHANISM (knock numid 5
# off baseline, fire the add event, assert both numids return to baseline); the
# firmware race itself needs a physical replug as final validation. It writes
# mixer state, so it is invasive-only (⚑1b, 11-C).

# The targets are whatever Ansible templated into the installed oneshot —
# parse them from the unit so the probe never drifts from deployed values.
xvf_pcm_restore_target() { # $1 = numid
  run_remote_root "systemctl cat ${XVF_PCM_RESTORE_UNIT} 2>/dev/null | grep -oE 'numid=$1 [0-9]+' | head -1 | grep -oE '[0-9]+\$'" 2>/dev/null | tr -d '\r\n'
}

xvf_pcm_value() { # $1 = numid
  # Anchor on ': values=' — the '; type=INTEGER,...,values=N,...' metadata
  # line also contains 'values=' (the channel count), so an unanchored match
  # reads the wrong line.
  run_remote_root "amixer -c Array cget numid=$1" 2>/dev/null \
    | grep -oE ': values=[0-9]+' | grep -oE '[0-9]+' | head -1
}

run_xvf_pcm_restore_probe() {
  if [[ "${RADIOBOX_VERIFY_INVASIVE:-0}" != "1" ]]; then
    probe_pass "Probe XVF3: skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1); the probe writes a decoy mixer level"
    return 0
  fi

  if ! xvf_present; then
    probe_pass "Probe XVF3: skipped — no XVF3800 (USB ${XVF_USB_ID}) on this host; PCM-baseline restore is an XVF-host concern"
    return 0
  fi

  local xvf3_baseline xvf3_out_gain xvf3_decoy xvf3_v5 xvf3_v6 xvf3_restored=false
  xvf3_baseline="$(xvf_pcm_restore_target 5)"
  xvf3_out_gain="$(xvf_pcm_restore_target 6)"
  if [[ -z "$xvf3_baseline" || -z "$xvf3_out_gain" ]]; then
    probe_fail "Probe XVF3: cannot exercise the restore — ${XVF_PCM_RESTORE_UNIT} is not installed or lacks its 'numid=5 <baseline>' / 'numid=6 <out-gain>' applies (the verification role's XVF restore check names the defect)"
    return 0
  fi

  if (( xvf3_baseline >= 10 )); then xvf3_decoy=$(( xvf3_baseline - 10 )); else xvf3_decoy=$(( xvf3_baseline + 10 )); fi
  if run_remote_root "amixer -c Array cset numid=5 ${xvf3_decoy} >/dev/null && udevadm trigger --action=add /sys/class/sound/\$(readlink /proc/asound/Array)" 2>/dev/null; then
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
}

run_xvf_pcm_restore_probe

if (( failures > 0 )); then
  die "$failures verification probe(s) failed. See individual FAIL lines above."
fi

log "All verification probes passed."
