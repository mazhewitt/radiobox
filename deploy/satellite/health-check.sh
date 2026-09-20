#!/usr/bin/env bash
# Radiobox health-check.sh - Fast runtime health check for deployed targets
#
# Usage: health-check.sh [--json]
#
# This script provides a fast operator-facing health check for deployed Radiobox
# targets. It checks service health via systemctl unit state and loopback health
# endpoints, classifies results, and produces a clear pass/degraded/fail result.
#
# Exit codes:
#   0 = healthy
#   1 = degraded
#   2 = failed
#
# Output modes:
#   Default: terse human summary
#   --json:  full machine-readable payload with checks array per spec contract

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

source "$REPO_ROOT/deploy/lib/remote.sh"

# ---------------------------------------------------------------------------
# Configuration
# ---------------------------------------------------------------------------

HEALTH_CHECK_TIMEOUT_S=5

# Service unit names for systemctl probes
GLUETUN_UNIT="radiobox-gluetun.service"
ORCHESTRATOR_UNIT="radiobox-orchestrator.service"
RESOLVER_UNIT="radiobox-resolver.service"
PIPER_UNIT="radiobox-piper.service"
WAKEWORD_UNIT="radiobox-wakeword.service"
# Conditional audio-engine units (pipewire-airplay-zones): only installed when
# pipewire_enabled. Absent on non-pipewire hosts → reported `skipped`, not failed.
PIPEWIRE_UNIT="radiobox-pipewire.service"
AIRPLAY_UNIT="radiobox-airplay.service"

# Gluetun container name for health endpoint probes
GLUETUN_CONTAINER_NAME="radiobox-gluetun"
# PipeWire container name for the baked-HealthCmd probe (pw-cli info 0).
PIPEWIRE_CONTAINER_NAME="radiobox-pipewire"

# Health endpoint URLs
GLUETUN_HEALTH_URL="http://127.0.0.1:9999/"
ORCHESTRATOR_HEALTH_URL="http://127.0.0.1:8080/health"
RESOLVER_HEALTH_URL="http://127.0.0.1:3000/health"
PIPER_HEALTH_URL="http://127.0.0.1:8091/health"
WAKEWORD_HEALTH_URL="http://127.0.0.1:8081/health"
# The airplay sidecar binds 0.0.0.0:8730 (airplay_sidecar_port); /status returns
# JSON with a `reachable` flag (Onkyo reachability — informational, not health).
AIRPLAY_STATUS_URL="http://127.0.0.1:8730/status"

# Output mode (human or json)
OUTPUT_MODE="human"
if [[ "${1:-}" == "--json" ]]; then
    OUTPUT_MODE="json"
fi

# ---------------------------------------------------------------------------
# State
# ---------------------------------------------------------------------------

CHECKED_AT="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"

# Each check record: status (healthy|degraded|failed|skipped), required, message
GLUETUN_STATUS=""
GLUETUN_REQUIRED="true"
GLUETUN_MESSAGE=""
GLUETUN_DETAIL="{}"

ORCHESTRATOR_STATUS=""
ORCHESTRATOR_REQUIRED="true"
ORCHESTRATOR_MESSAGE=""
ORCHESTRATOR_DETAIL="{}"

RESOLVER_STATUS=""
RESOLVER_REQUIRED="true"
RESOLVER_MESSAGE=""
RESOLVER_DETAIL="{}"

PIPER_STATUS=""
PIPER_REQUIRED="true"
PIPER_MESSAGE=""

WAKEWORD_STATUS=""
WAKEWORD_REQUIRED="true"
WAKEWORD_MESSAGE=""
WAKEWORD_DETAIL="{}"

# Conditional (pipewire_enabled). required=false: absent → skipped, never fails
# the overall result on a non-pipewire host.
PIPEWIRE_STATUS=""
PIPEWIRE_REQUIRED="false"
PIPEWIRE_MESSAGE=""
PIPEWIRE_DETAIL="{}"

AIRPLAY_STATUS=""
AIRPLAY_REQUIRED="false"
AIRPLAY_MESSAGE=""
AIRPLAY_DETAIL="{}"

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

load_vm_target() {
    load_vm_target_from_env
}

# systemctl_is_active returns "active", "inactive", or "unknown" for a unit.
systemctl_is_active() {
    local unit="$1"
    run_remote_root "systemctl is-active --quiet '$unit' 2>/dev/null && echo active || echo inactive" 2>/dev/null || echo "unknown"
}

# unit_is_installed returns "yes" if the (Quadlet-generated) unit exists on the
# target, "no" otherwise. Used to distinguish "conditional service not deployed
# on this host" (→ skipped) from "deployed but down" (→ failed). `systemctl cat`
# exits non-zero when the unit is unknown to systemd.
unit_is_installed() {
    local unit="$1"
    run_remote_root "systemctl cat '$unit' >/dev/null 2>&1 && echo yes || echo no" 2>/dev/null || echo "no"
}

# ---------------------------------------------------------------------------
# Check: Gluetun
# ---------------------------------------------------------------------------

check_gluetun() {
    local unit_state
    unit_state="$(systemctl_is_active "$GLUETUN_UNIT")"

    if [[ "$unit_state" == "inactive" || "$unit_state" == "unknown" ]]; then
        GLUETUN_STATUS="failed"
        GLUETUN_MESSAGE="gluetun service unit is not active (state=$unit_state)"
        return
    fi

    # Unit is active; verify Gluetun's container-local health endpoint.
    local tunnel_up killswitch_on
    tunnel_up="$(run_remote_root "podman exec ${GLUETUN_CONTAINER_NAME} wget -qO- --timeout=${HEALTH_CHECK_TIMEOUT_S} ${GLUETUN_HEALTH_URL} >/dev/null && echo true || echo false" 2>/dev/null || echo "false")"

    if [[ "$tunnel_up" != "true" ]]; then
        GLUETUN_STATUS="degraded"
        GLUETUN_MESSAGE="gluetun unit active but health endpoint is not ready"
        GLUETUN_DETAIL="{\"tunnel_up\":false}"
        return
    fi

    killswitch_on="$(run_remote_root "grep -qE '^(GLUETUN_FIREWALL|FIREWALL)=on$' /etc/radiobox/gluetun.env 2>/dev/null && echo true || echo false" 2>/dev/null || echo "false")"

    GLUETUN_STATUS="healthy"
    GLUETUN_MESSAGE="gluetun is running and VPN tunnel is established"
    GLUETUN_DETAIL="{\"tunnel_up\":true,\"killswitch_on\":$([[ "$killswitch_on" == "true" ]] && echo true || echo false)}"
}

# ---------------------------------------------------------------------------
# Check: Orchestrator
# ---------------------------------------------------------------------------

check_orchestrator() {
    local unit_state
    unit_state="$(systemctl_is_active "$ORCHESTRATOR_UNIT")"

    if [[ "$unit_state" == "inactive" || "$unit_state" == "unknown" ]]; then
        ORCHESTRATOR_STATUS="failed"
        ORCHESTRATOR_MESSAGE="orchestrator service unit is not active (state=$unit_state)"
        return
    fi

    # Unit is active; probe the health endpoint
    local result
    result="$(run_remote_root "curl -fsSL --max-time ${HEALTH_CHECK_TIMEOUT_S} ${ORCHESTRATOR_HEALTH_URL}" 2>/dev/null || true)"

    if [[ -z "$result" ]]; then
        ORCHESTRATOR_STATUS="failed"
        ORCHESTRATOR_MESSAGE="orchestrator unit active but health endpoint unreachable"
        return
    fi

    # Validate JSON structure
    if ! echo "$result" | python3 -c "import sys,json; d=json.load(sys.stdin); assert isinstance(d.get('orchestrator',{}).get('running'),bool)" 2>/dev/null; then
        ORCHESTRATOR_STATUS="failed"
        ORCHESTRATOR_MESSAGE="orchestrator health endpoint returned malformed response"
        return
    fi

    # Check resolver reachability
    local resolver_reachable
    resolver_reachable="$(echo "$result" | python3 -c "import sys,json; print(bool(json.load(sys.stdin).get('resolver',{}).get('reachable',False)))" 2>/dev/null || echo "false")"

    # On-demand ranker liveness, from the synthetic probe the orchestrator runs
    # in the background and surfaces as a `ranker` block. Informational by spec
    # ("A degraded ranker MUST NOT fail the orchestrator health response"), so a
    # degraded probe is a WARN here (degraded, exit 1) and never `failed`. An
    # orchestrator too old to carry the block reads as `unknown`, also not a
    # failure. `unknown` is also the pre-first-probe state during the initial
    # delay, so it must not WARN either.
    local ranker_status ranker_last_probe_at ranker_reason ranker_detail
    ranker_status="$(echo "$result" | python3 -c "import sys,json; print(json.load(sys.stdin).get('ranker',{}).get('status') or 'unknown')" 2>/dev/null || echo "unknown")"
    ranker_last_probe_at="$(echo "$result" | python3 -c "import sys,json; print(json.dumps(json.load(sys.stdin).get('ranker',{}).get('last_probe_at')))" 2>/dev/null || echo "null")"
    ranker_reason="$(echo "$result" | python3 -c "import sys,json; print(json.load(sys.stdin).get('ranker',{}).get('reason') or 'no reason reported')" 2>/dev/null || echo "no reason reported")"
    ranker_detail="\"ranker_status\":\"$ranker_status\",\"ranker_last_probe_at\":$ranker_last_probe_at"

    # A10 speaker reachability, from the consecutive-failure counter the EQ
    # applies maintain. Best-effort *cosmetic* device: an A10 off the network
    # must NOT change ORCHESTRATOR_STATUS (it is not a liveness failure and a
    # flat speaker is not a broken box) — it only annotates the message and
    # detail. An orchestrator too old to carry the block reads as reachable.
    local a10_reachable a10_last_error a10_detail a10_suffix
    a10_reachable="$(echo "$result" | python3 -c "import sys,json; print(json.load(sys.stdin).get('a10',{}).get('reachable',True))" 2>/dev/null || echo "True")"
    a10_last_error="$(echo "$result" | python3 -c "import sys,json; print(json.load(sys.stdin).get('a10',{}).get('last_error') or 'no reason reported')" 2>/dev/null || echo "no reason reported")"
    a10_suffix=""
    if [[ "$a10_reachable" == "True" ]]; then
        a10_detail="\"a10_reachable\":true"
    else
        a10_detail="\"a10_reachable\":false"
        a10_suffix=" (A10 unreachable: $a10_last_error)"
    fi

    if [[ "$resolver_reachable" != "True" ]]; then
        ORCHESTRATOR_STATUS="degraded"
        ORCHESTRATOR_MESSAGE="orchestrator healthy but resolver unreachable$a10_suffix"
        ORCHESTRATOR_DETAIL="{\"resolver_reachable\":false,$ranker_detail,$a10_detail}"
        return
    fi

    if [[ "$ranker_status" == "degraded" ]]; then
        ORCHESTRATOR_STATUS="degraded"
        ORCHESTRATOR_MESSAGE="orchestrator healthy but on-demand ranker degraded: $ranker_reason$a10_suffix"
        ORCHESTRATOR_DETAIL="{\"resolver_reachable\":true,$ranker_detail,$a10_detail}"
        return
    fi

    ORCHESTRATOR_STATUS="healthy"
    ORCHESTRATOR_MESSAGE="orchestrator is running and healthy"
    if [[ "$ranker_status" == "unknown" ]]; then
        ORCHESTRATOR_MESSAGE="$ORCHESTRATOR_MESSAGE (ranker probe not yet run)"
    else
        ORCHESTRATOR_MESSAGE="$ORCHESTRATOR_MESSAGE (ranker ${ranker_status}, probed ${ranker_last_probe_at//\"/})"
    fi
    ORCHESTRATOR_MESSAGE="$ORCHESTRATOR_MESSAGE$a10_suffix"
    ORCHESTRATOR_DETAIL="{\"resolver_reachable\":true,$ranker_detail,$a10_detail}"
}

# ---------------------------------------------------------------------------
# Check: Resolver
# ---------------------------------------------------------------------------

check_resolver() {
    local unit_state
    unit_state="$(systemctl_is_active "$RESOLVER_UNIT")"

    if [[ "$unit_state" == "inactive" || "$unit_state" == "unknown" ]]; then
        RESOLVER_STATUS="failed"
        RESOLVER_MESSAGE="resolver service unit is not active (state=$unit_state)"
        return
    fi

    local result
    result="$(run_remote_root "curl -fsSL --max-time ${HEALTH_CHECK_TIMEOUT_S} ${RESOLVER_HEALTH_URL}" 2>/dev/null || true)"

    if [[ -z "$result" ]]; then
        RESOLVER_STATUS="failed"
        RESOLVER_MESSAGE="resolver unit active but health endpoint unreachable"
        return
    fi

    if ! echo "$result" | python3 -c "import sys,json; d=json.load(sys.stdin); assert isinstance(d.get('resolver',{}).get('running'),bool)" 2>/dev/null; then
        RESOLVER_STATUS="failed"
        RESOLVER_MESSAGE="resolver health endpoint returned malformed response"
        return
    fi

    local vpn_connected browser_running
    vpn_connected="$(echo "$result" | python3 -c "import sys,json; print(bool(json.load(sys.stdin).get('vpn',{}).get('connected',False)))" 2>/dev/null || echo "false")"
    browser_running="$(echo "$result" | python3 -c "import sys,json; print(bool(json.load(sys.stdin).get('browser',{}).get('running',False)))" 2>/dev/null || echo "false")"

    local detail="{\"vpn_connected\":$([[ "$vpn_connected" == "True" ]] && echo true || echo false),\"browser_running\":$([[ "$browser_running" == "True" ]] && echo true || echo false)}"

    if [[ "$vpn_connected" != "True" ]]; then
        RESOLVER_STATUS="degraded"
        RESOLVER_MESSAGE="resolver is running but VPN is not connected"
        RESOLVER_DETAIL="$detail"
        return
    fi

    if [[ "$browser_running" != "True" ]]; then
        RESOLVER_STATUS="degraded"
        RESOLVER_MESSAGE="resolver is running but browser is not running"
        RESOLVER_DETAIL="$detail"
        return
    fi

    RESOLVER_STATUS="healthy"
    RESOLVER_MESSAGE="resolver is running and healthy"
    RESOLVER_DETAIL="$detail"
}

# ---------------------------------------------------------------------------
# Check: Piper (TTS)
# ---------------------------------------------------------------------------

check_piper() {
    local unit_state
    unit_state="$(systemctl_is_active "$PIPER_UNIT")"

    if [[ "$unit_state" == "inactive" || "$unit_state" == "unknown" ]]; then
        PIPER_STATUS="failed"
        PIPER_MESSAGE="piper service unit is not active (state=$unit_state)"
        return
    fi

    local result
    result="$(run_remote_root "curl -fsSL --max-time ${HEALTH_CHECK_TIMEOUT_S} ${PIPER_HEALTH_URL}" 2>/dev/null || true)"

    if [[ -z "$result" ]]; then
        PIPER_STATUS="failed"
        PIPER_MESSAGE="piper unit active but health endpoint unreachable"
        return
    fi

    if ! echo "$result" | python3 -c "import sys,json; d=json.load(sys.stdin); assert d.get('ready') is True" 2>/dev/null; then
        PIPER_STATUS="failed"
        PIPER_MESSAGE="piper health endpoint returned malformed response"
        return
    fi

    PIPER_STATUS="healthy"
    PIPER_MESSAGE="piper is running and ready"
}

# ---------------------------------------------------------------------------
# Check: Wakeword
# ---------------------------------------------------------------------------

check_wakeword() {
    local unit_state
    unit_state="$(systemctl_is_active "$WAKEWORD_UNIT")"

    if [[ "$unit_state" == "inactive" || "$unit_state" == "unknown" ]]; then
        WAKEWORD_STATUS="failed"
        WAKEWORD_MESSAGE="wakeword service unit is not active (state=$unit_state)"
        return
    fi

    # Probe /health capturing the HTTP status code. We deliberately do NOT use
    # curl -f here: a stalled audio capture loop returns HTTP 503 with a
    # well-formed body (audio_loop_alive=false), and -f would discard it as a
    # bare "unreachable". Splitting the trailing HTTPSTATUS:<code> marker lets
    # us classify the stall distinctly. (self-healing-unattended-operation)
    local raw result http_code
    raw="$(run_remote_root "curl -sSL --max-time ${HEALTH_CHECK_TIMEOUT_S} -w 'HTTPSTATUS:%{http_code}' ${WAKEWORD_HEALTH_URL}" 2>/dev/null || true)"
    http_code="${raw##*HTTPSTATUS:}"
    result="${raw%HTTPSTATUS:*}"

    # The status marker must be present and well-formed. If curl exits non-zero
    # mid-response (connection reset, TLS error, SIGPIPE) the `|| true` above
    # leaves `raw` as a marker-less body and `http_code` as that whole body — a
    # strict 3-digit check rejects it so a partial JSON response can't be
    # mis-read as healthy. Also covers empty output and curl's "000" sentinel.
    if [[ ! "$http_code" =~ ^[0-9]{3}$ || "$http_code" == "000" ]]; then
        WAKEWORD_STATUS="failed"
        WAKEWORD_MESSAGE="wakeword unit active but health endpoint unreachable"
        return
    fi

    # HTTP 503 = stalled audio capture loop (the watchdog carve-out). Classify
    # as failed (not a parse error) and surface the stall explicitly so the
    # operator sees the loop froze rather than the unit being down. The
    # container watchdog (HealthOnFailure=kill) restarts it automatically.
    if [[ "$http_code" == "503" ]]; then
        local ms_ago
        ms_ago="$(echo "$result" | python3 -c "import sys,json; v=json.load(sys.stdin).get('audio_loop_last_tick_ms_ago'); print(v if isinstance(v,int) else 'null')" 2>/dev/null || echo "null")"
        WAKEWORD_STATUS="failed"
        WAKEWORD_MESSAGE="wakeword audio capture loop stalled (health 503); container watchdog restarts it"
        WAKEWORD_DETAIL="{\"audio_loop_alive\":false,\"audio_loop_last_tick_ms_ago\":${ms_ago}}"
        return
    fi

    if ! echo "$result" | python3 -c "import sys,json; d=json.load(sys.stdin); assert isinstance(d.get('running'),bool) and isinstance(d.get('enabled'),bool) and isinstance(d.get('capture_ms'),int) and isinstance(d.get('vad_tail_ms'),int) and isinstance(d.get('vad_no_speech_ms'),int)" 2>/dev/null; then
        WAKEWORD_STATUS="failed"
        WAKEWORD_MESSAGE="wakeword health endpoint returned malformed response"
        return
    fi

    local enabled input_mode capture_device_visible playback_device_visible orchestrator_reachable orchestrator_base_url
    enabled="$(echo "$result" | python3 -c "import sys,json; print(json.load(sys.stdin).get('enabled',False))" 2>/dev/null || echo "false")"
    input_mode="$(echo "$result" | python3 -c "import sys,json; print(json.load(sys.stdin).get('input_mode','unknown'))" 2>/dev/null || echo "unknown")"
    capture_device_visible="$(echo "$result" | python3 -c "import sys,json; print(bool(json.load(sys.stdin).get('capture_device_visible',False)))" 2>/dev/null || echo "false")"
    playback_device_visible="$(echo "$result" | python3 -c "import sys,json; print(bool(json.load(sys.stdin).get('playback_device_visible',False)))" 2>/dev/null || echo "false")"
    orchestrator_reachable="$(echo "$result" | python3 -c "import sys,json; print(bool(json.load(sys.stdin).get('orchestrator',{}).get('reachable',False)))" 2>/dev/null || echo "false")"
    orchestrator_base_url="$(echo "$result" | python3 -c "import sys,json; print(json.load(sys.stdin).get('orchestrator',{}).get('base_url',''))" 2>/dev/null || echo "")"

    local detail="{\"enabled\":$([[ "$enabled" == "True" ]] && echo true || echo false),\"input_mode\":\"$input_mode\",\"capture_device_visible\":$([[ "$capture_device_visible" == "True" ]] && echo true || echo false),\"playback_device_visible\":$([[ "$playback_device_visible" == "True" ]] && echo true || echo false),\"orchestrator_reachable\":$([[ "$orchestrator_reachable" == "True" ]] && echo true || echo false)}"

    if [[ "$enabled" != "True" ]]; then
        WAKEWORD_STATUS="degraded"
        WAKEWORD_MESSAGE="wakeword service is running but disabled"
        WAKEWORD_DETAIL="$detail"
        return
    fi

    if [[ "$input_mode" == "alsa" && "$capture_device_visible" != "True" ]]; then
        WAKEWORD_STATUS="degraded"
        WAKEWORD_MESSAGE="wakeword is in ALSA mode but no capture device is visible"
        WAKEWORD_DETAIL="$detail"
        return
    fi

    if [[ "$orchestrator_reachable" != "True" ]]; then
        WAKEWORD_STATUS="degraded"
        WAKEWORD_MESSAGE="wakeword is running but orchestrator is unreachable"
        WAKEWORD_DETAIL="$detail"
        return
    fi

    WAKEWORD_STATUS="healthy"
    WAKEWORD_MESSAGE="wakeword is running and healthy"
    WAKEWORD_DETAIL="$detail"
}

# ---------------------------------------------------------------------------
# Check: PipeWire audio engine (conditional — pipewire_enabled)
# ---------------------------------------------------------------------------

check_pipewire() {
    if [[ "$(unit_is_installed "$PIPEWIRE_UNIT")" != "yes" ]]; then
        PIPEWIRE_STATUS="skipped"
        PIPEWIRE_MESSAGE="pipewire not deployed on this host (pipewire_enabled=false)"
        return
    fi

    local unit_state
    unit_state="$(systemctl_is_active "$PIPEWIRE_UNIT")"
    if [[ "$unit_state" == "inactive" || "$unit_state" == "unknown" ]]; then
        PIPEWIRE_STATUS="failed"
        PIPEWIRE_MESSAGE="pipewire service unit is not active (state=$unit_state)"
        return
    fi

    # No HTTP endpoint; reuse the Quadlet's baked HealthCmd (pw-cli info 0) via
    # `podman healthcheck run` — exits 0 iff the graph answers.
    local graph_ok
    graph_ok="$(run_remote_root "podman healthcheck run ${PIPEWIRE_CONTAINER_NAME} >/dev/null 2>&1 && echo true || echo false" 2>/dev/null || echo "false")"

    if [[ "$graph_ok" != "true" ]]; then
        PIPEWIRE_STATUS="degraded"
        PIPEWIRE_MESSAGE="pipewire unit active but the graph is not answering (pw-cli info 0 failed)"
        PIPEWIRE_DETAIL="{\"graph_ok\":false}"
        return
    fi

    PIPEWIRE_STATUS="healthy"
    PIPEWIRE_MESSAGE="pipewire is running and the graph is answering"
    PIPEWIRE_DETAIL="{\"graph_ok\":true}"
}

# ---------------------------------------------------------------------------
# Check: AirPlay sidecar (conditional — pipewire_enabled)
# ---------------------------------------------------------------------------

check_airplay() {
    if [[ "$(unit_is_installed "$AIRPLAY_UNIT")" != "yes" ]]; then
        AIRPLAY_STATUS="skipped"
        AIRPLAY_MESSAGE="airplay sidecar not deployed on this host (pipewire_enabled=false)"
        return
    fi

    local unit_state
    unit_state="$(systemctl_is_active "$AIRPLAY_UNIT")"
    if [[ "$unit_state" == "inactive" || "$unit_state" == "unknown" ]]; then
        AIRPLAY_STATUS="failed"
        AIRPLAY_MESSAGE="airplay service unit is not active (state=$unit_state)"
        return
    fi

    local result
    result="$(run_remote_root "curl -fsSL --max-time ${HEALTH_CHECK_TIMEOUT_S} ${AIRPLAY_STATUS_URL}" 2>/dev/null || true)"

    if [[ -z "$result" ]]; then
        AIRPLAY_STATUS="failed"
        AIRPLAY_MESSAGE="airplay unit active but /status endpoint unreachable"
        return
    fi

    # The sidecar is HEALTHY whenever /status answers with valid JSON. `reachable`
    # (Onkyo present + session can establish) is informational — an off/idle Onkyo
    # is normal, not a sidecar fault — so it goes in detail, not the status.
    local reachable
    reachable="$(echo "$result" | python3 -c "import sys,json; print(bool(json.load(sys.stdin).get('reachable',False)))" 2>/dev/null || echo "__malformed__")"

    if [[ "$reachable" == "__malformed__" ]]; then
        AIRPLAY_STATUS="failed"
        AIRPLAY_MESSAGE="airplay /status returned malformed response"
        return
    fi

    AIRPLAY_STATUS="healthy"
    AIRPLAY_MESSAGE="airplay sidecar is running and /status is answering"
    AIRPLAY_DETAIL="{\"onkyo_reachable\":$([[ "$reachable" == "True" ]] && echo true || echo false)}"
}

# ---------------------------------------------------------------------------
# Classification
# ---------------------------------------------------------------------------

count_by_status() {
    local status="$1"
    local count=0
    for s in "$GLUETUN_STATUS" "$ORCHESTRATOR_STATUS" "$RESOLVER_STATUS" "$PIPER_STATUS" "$WAKEWORD_STATUS" "$PIPEWIRE_STATUS" "$AIRPLAY_STATUS"; do
        if [[ "$s" == "$status" ]]; then
            count=$((count + 1))
        fi
    done
    echo "$count"
}

# ---------------------------------------------------------------------------
# Human summary output
# ---------------------------------------------------------------------------

print_human_summary() {
    local healthy_count failed_count degraded_count skipped_count
    healthy_count="$(count_by_status "healthy")"
    degraded_count="$(count_by_status "degraded")"
    failed_count="$(count_by_status "failed")"
    skipped_count="$(count_by_status "skipped")"

    echo "Radiobox Health Check"
    echo "====================="
    echo ""
    echo "Service Status:"
    printf "  Gluetun:      %s %s\n" "$GLUETUN_STATUS" "${GLUETUN_MESSAGE:+($GLUETUN_MESSAGE)}"
    printf "  Orchestrator: %s %s\n" "$ORCHESTRATOR_STATUS" "${ORCHESTRATOR_MESSAGE:+($ORCHESTRATOR_MESSAGE)}"
    printf "  Resolver:     %s %s\n" "$RESOLVER_STATUS" "${RESOLVER_MESSAGE:+($RESOLVER_MESSAGE)}"
    printf "  Piper:        %s %s\n" "$PIPER_STATUS" "${PIPER_MESSAGE:+($PIPER_MESSAGE)}"
    printf "  Wakeword:     %s %s\n" "$WAKEWORD_STATUS" "${WAKEWORD_MESSAGE:+($WAKEWORD_MESSAGE)}"
    printf "  PipeWire:     %s %s\n" "$PIPEWIRE_STATUS" "${PIPEWIRE_MESSAGE:+($PIPEWIRE_MESSAGE)}"
    printf "  AirPlay:      %s %s\n" "$AIRPLAY_STATUS" "${AIRPLAY_MESSAGE:+($AIRPLAY_MESSAGE)}"
    echo ""
    echo "Summary:"
    echo "  Healthy:  $healthy_count services"
    echo "  Degraded: $degraded_count services"
    echo "  Failed:   $failed_count services"
    echo "  Skipped:  $skipped_count services"
    echo ""

    if [[ "$failed_count" -gt 0 ]]; then
        echo "Overall Status: FAILED"
        echo "  Some required services are not responding."
        return 2
    elif [[ "$degraded_count" -gt 0 ]]; then
        echo "Overall Status: DEGRADED"
        echo "  Services are reachable but some capabilities are unavailable."
        return 1
    else
        echo "Overall Status: HEALTHY"
        echo "  All services are healthy and fully functional."
        return 0
    fi
}

# ---------------------------------------------------------------------------
# JSON output (device-health spec contract)
# ---------------------------------------------------------------------------

print_json_output() {
    local target_provider target_host
    target_provider="${VM_PROVIDER:-unknown}"
    target_host="${VM_HOST:-$VM_INSTANCE_NAME}"

    local healthy_count failed_count degraded_count skipped_count
    healthy_count="$(count_by_status "healthy")"
    degraded_count="$(count_by_status "degraded")"
    failed_count="$(count_by_status "failed")"
    skipped_count="$(count_by_status "skipped")"

    local overall="healthy"
    if [[ "$failed_count" -gt 0 ]]; then
        overall="failed"
    elif [[ "$degraded_count" -gt 0 ]]; then
        overall="degraded"
    fi

    export _HC_GLUETUN_STATUS="$GLUETUN_STATUS"
    export _HC_GLUETUN_REQUIRED="$GLUETUN_REQUIRED"
    export _HC_GLUETUN_MESSAGE="$GLUETUN_MESSAGE"
    export _HC_GLUETUN_DETAIL="$GLUETUN_DETAIL"
    export _HC_ORCHESTRATOR_STATUS="$ORCHESTRATOR_STATUS"
    export _HC_ORCHESTRATOR_REQUIRED="$ORCHESTRATOR_REQUIRED"
    export _HC_ORCHESTRATOR_MESSAGE="$ORCHESTRATOR_MESSAGE"
    export _HC_ORCHESTRATOR_DETAIL="$ORCHESTRATOR_DETAIL"
    export _HC_RESOLVER_STATUS="$RESOLVER_STATUS"
    export _HC_RESOLVER_REQUIRED="$RESOLVER_REQUIRED"
    export _HC_RESOLVER_MESSAGE="$RESOLVER_MESSAGE"
    export _HC_RESOLVER_DETAIL="$RESOLVER_DETAIL"
    export _HC_PIPER_STATUS="$PIPER_STATUS"
    export _HC_PIPER_REQUIRED="$PIPER_REQUIRED"
    export _HC_PIPER_MESSAGE="$PIPER_MESSAGE"
    export _HC_WAKEWORD_STATUS="$WAKEWORD_STATUS"
    export _HC_WAKEWORD_REQUIRED="$WAKEWORD_REQUIRED"
    export _HC_WAKEWORD_MESSAGE="$WAKEWORD_MESSAGE"
    export _HC_WAKEWORD_DETAIL="$WAKEWORD_DETAIL"
    export _HC_PIPEWIRE_STATUS="$PIPEWIRE_STATUS"
    export _HC_PIPEWIRE_REQUIRED="$PIPEWIRE_REQUIRED"
    export _HC_PIPEWIRE_MESSAGE="$PIPEWIRE_MESSAGE"
    export _HC_PIPEWIRE_DETAIL="$PIPEWIRE_DETAIL"
    export _HC_AIRPLAY_STATUS="$AIRPLAY_STATUS"
    export _HC_AIRPLAY_REQUIRED="$AIRPLAY_REQUIRED"
    export _HC_AIRPLAY_MESSAGE="$AIRPLAY_MESSAGE"
    export _HC_AIRPLAY_DETAIL="$AIRPLAY_DETAIL"
    export _HC_OVERALL="$overall"
    export _HC_CHECKED_AT="$CHECKED_AT"
    export _HC_TARGET_PROVIDER="$target_provider"
    export _HC_TARGET_HOST="$target_host"
    export _HC_HEALTHY="$healthy_count"
    export _HC_DEGRADED="$degraded_count"
    export _HC_FAILED="$failed_count"
    export _HC_SKIPPED="$skipped_count"

    python3 -c '
import json, os

checks = [
    {
        "service": "gluetun",
        "status": os.environ["_HC_GLUETUN_STATUS"],
        "required": os.environ["_HC_GLUETUN_REQUIRED"] == "true",
        "message": os.environ["_HC_GLUETUN_MESSAGE"],
        "detail": json.loads(os.environ["_HC_GLUETUN_DETAIL"])
    },
    {
        "service": "orchestrator",
        "status": os.environ["_HC_ORCHESTRATOR_STATUS"],
        "required": os.environ["_HC_ORCHESTRATOR_REQUIRED"] == "true",
        "message": os.environ["_HC_ORCHESTRATOR_MESSAGE"],
        "detail": json.loads(os.environ["_HC_ORCHESTRATOR_DETAIL"])
    },
    {
        "service": "resolver",
        "status": os.environ["_HC_RESOLVER_STATUS"],
        "required": os.environ["_HC_RESOLVER_REQUIRED"] == "true",
        "message": os.environ["_HC_RESOLVER_MESSAGE"],
        "detail": json.loads(os.environ["_HC_RESOLVER_DETAIL"])
    },
    {
        "service": "piper",
        "status": os.environ["_HC_PIPER_STATUS"],
        "required": os.environ["_HC_PIPER_REQUIRED"] == "true",
        "message": os.environ["_HC_PIPER_MESSAGE"],
        "detail": {}
    },
    {
        "service": "wakeword",
        "status": os.environ["_HC_WAKEWORD_STATUS"],
        "required": os.environ["_HC_WAKEWORD_REQUIRED"] == "true",
        "message": os.environ["_HC_WAKEWORD_MESSAGE"],
        "detail": json.loads(os.environ["_HC_WAKEWORD_DETAIL"])
    },
    {
        "service": "pipewire",
        "status": os.environ["_HC_PIPEWIRE_STATUS"],
        "required": os.environ["_HC_PIPEWIRE_REQUIRED"] == "true",
        "message": os.environ["_HC_PIPEWIRE_MESSAGE"],
        "detail": json.loads(os.environ["_HC_PIPEWIRE_DETAIL"])
    },
    {
        "service": "airplay",
        "status": os.environ["_HC_AIRPLAY_STATUS"],
        "required": os.environ["_HC_AIRPLAY_REQUIRED"] == "true",
        "message": os.environ["_HC_AIRPLAY_MESSAGE"],
        "detail": json.loads(os.environ["_HC_AIRPLAY_DETAIL"])
    },
]

print(json.dumps({
    "overall": os.environ["_HC_OVERALL"],
    "checked_at": os.environ["_HC_CHECKED_AT"],
    "target": {
        "provider": os.environ["_HC_TARGET_PROVIDER"],
        "host": os.environ["_HC_TARGET_HOST"]
    },
    "checks": checks,
    "summary": {
        "healthy": int(os.environ["_HC_HEALTHY"]),
        "degraded": int(os.environ["_HC_DEGRADED"]),
        "failed": int(os.environ["_HC_FAILED"]),
        "skipped": int(os.environ["_HC_SKIPPED"])
    }
}, indent=2))
'

    if [[ "$failed_count" -gt 0 ]]; then
        return 2
    elif [[ "$degraded_count" -gt 0 ]]; then
        return 1
    else
        return 0
    fi
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

main() {
    load_vm_target

    log "Starting health check for ${VM_HOST:-$VM_INSTANCE_NAME}"

    check_gluetun
    check_orchestrator
    check_resolver
    check_piper
    check_wakeword
    check_pipewire
    check_airplay

    if [[ "$OUTPUT_MODE" == "json" ]]; then
        print_json_output
    else
        print_human_summary
    fi
}

# Only run when executed directly, not when sourced (lets tests source the
# script and exercise individual check_* functions with stubbed remotes).
if [[ "${BASH_SOURCE[0]}" == "${0}" ]]; then
    main "$@"
fi
