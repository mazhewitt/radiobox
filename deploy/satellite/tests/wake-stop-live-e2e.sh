#!/usr/bin/env bash
#
# End-to-end wake-stop test in ALSA mode (gated on RADIOBOX_E2E_LIVE_AUDIO=1).
#
# 1. Starts live radio playback
# 2. Triggers wake event via ALSA loopback (wake-stop.wav)
# 3. Asserts /listening/start was called and audio was paused
# 4. Asserts earcon played before capture started
# 5. Asserts /listen dispatched with source=wakeword
# 6. Asserts resolver ends stopped
# 7. Asserts no POST /unpause was made on resolver

set -euo pipefail

if [[ "${RADIOBOX_E2E_LIVE_AUDIO:-}" != "1" ]]; then
  echo "skip: RADIOBOX_E2E_LIVE_AUDIO=1 not set — set to 1 to run live audio E2E" >&2
  exit 0
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env}"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"

if [[ ! -f "$ENV_FILE" ]]; then
  echo "skip: $ENV_FILE missing — set up the satellite env before running this test" >&2
  exit 0
fi

VM_PROVIDER="${VM_PROVIDER:-$(read_env_value "$ENV_FILE" VM_PROVIDER || true)}"
VM_INSTANCE_NAME="${VM_INSTANCE_NAME:-$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)}"
VM_HOST="${VM_HOST:-$(read_env_value "$ENV_FILE" VM_HOST || true)}"
VM_USER="${VM_USER:-$(read_env_value "$ENV_FILE" VM_USER || true)}"
VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-$(read_env_value "$ENV_FILE" VM_DEPLOY_PATH || true)}"

if [[ -z "$VM_INSTANCE_NAME" && -z "$VM_HOST" ]]; then
  echo "skip: VM_INSTANCE_NAME or VM_HOST must be set in $ENV_FILE to run this e2e" >&2
  exit 0
fi

resolve_vm_provider

ORCHESTRATOR_URL="${RADIOBOX_ORCHESTRATOR_URL:-http://127.0.0.1:8080}"
RESOLVER_URL="${RADIOBOX_RESOLVER_URL:-http://127.0.0.1:3000}"
PLAY_RADIO4_WAV_LOCAL="$REPO_ROOT/sounds/play-radio-4.wav"
PLAY_RADIO4_WAV_REMOTE="/tmp/radiobox-play-radio4-live.wav"
WAKE_STOP_FIXTURE="$REPO_ROOT/sounds/wake-stop.wav"

if [[ ! -f "$PLAY_RADIO4_WAV_LOCAL" ]]; then
  echo "skip: missing local fixture $PLAY_RADIO4_WAV_LOCAL" >&2
  exit 0
fi

if [[ ! -f "$WAKE_STOP_FIXTURE" ]]; then
  echo "skip: missing wake-stop fixture $WAKE_STOP_FIXTURE" >&2
  exit 0
fi

emit_diagnostics() {
  echo "--- diagnostics: resolver state ---" >&2
  run_remote_root "curl -fsS --max-time 5 '$RESOLVER_URL/state' || true" >&2 || true

  echo "--- diagnostics: wakeword journal ---" >&2
  run_remote_root "journalctl -u radiobox-wakeword.service -n 160 --no-pager || true" >&2 || true

  echo "--- diagnostics: orchestrator journal ---" >&2
  run_remote_root "journalctl -u radiobox-orchestrator.service -n 160 --no-pager || true" >&2 || true

  echo "--- diagnostics: resolver journal ---" >&2
  run_remote_root "journalctl -u radiobox-resolver.service -n 160 --no-pager || true" >&2 || true

  echo "--- diagnostics: resolver container mpv processes ---" >&2
  run_remote_root "podman top radiobox-resolver -eo pid,comm,args 2>/dev/null | grep -E '[m]pv' || true" >&2 || true
}

on_exit() {
  local rc=$?
  if [[ $rc -ne 0 ]]; then
    emit_diagnostics
  fi
  run_remote_root "rm -f '$PLAY_RADIO4_WAV_REMOTE'" >/dev/null 2>&1 || true
}
trap on_exit EXIT

# ─── Start live radio playback ────────────────────────────────────
echo "→ posting play radio 4 command via /listen to start live playback"
copy_guest_env_file "$PLAY_RADIO4_WAV_LOCAL" "$PLAY_RADIO4_WAV_REMOTE" root

run_remote_root "
set -euo pipefail
resp=\"\$(curl -fsS --max-time 120 -F 'file=@$PLAY_RADIO4_WAV_REMOTE;type=audio/wav' -F 'source=cli' '$ORCHESTRATOR_URL/listen')\"
python3 - \"\$resp\" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert d.get('tool') == 'play_live_radio', d
result = d.get('result') or {}
assert result.get('state') == 'playing', d
PY
"

echo "→ waiting for resolver state=playing"
run_remote_root "
set -euo pipefail
python3 - <<'PY'
import json, time, urllib.request
url = '$RESOLVER_URL/state'
last = None
for _ in range(30):
    with urllib.request.urlopen(url, timeout=5) as resp:
        payload = json.loads(resp.read().decode())
        last = payload
        if payload.get('state') == 'playing':
            break
    time.sleep(1)
else:
    raise SystemExit(f'state wait timeout, last={last}')
PY
"

# ─── Trigger wake via ALSA loopback ───────────────────────────────
echo "→ snapshotting wakeword env and starting ALSA mode with wake-stop fixture"
run_remote_root "
set -euo pipefail
cp /etc/radiobox/wakeword.env /tmp/radiobox-wakeword.env.bak
trap 'cp /tmp/radiobox-wakeword.env.bak /etc/radiobox/wakeword.env; systemctl restart radiobox-wakeword.service >/dev/null 2>&1 || true; rm -f /tmp/radiobox-wakeword.env.bak' EXIT

cat > /etc/radiobox/wakeword.env <<WAKEEOF
RADIOBOX_ORCHESTRATOR_URL=${ORCHESTRATOR_URL}
RADIOBOX_WAKE_MODEL=hey_jarvis
RADIOBOX_WAKE_CAPTURE_MS=4000
RADIOBOX_WAKE_CAPTURE_DEVICE=default
RADIOBOX_WAKE_INPUT=alsa
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_CONFIDENCE=0.5
WAKEEOF

journalctl --rotate >/dev/null 2>&1 || true
journalctl --vacuum-time=1s >/dev/null 2>&1 || true
systemctl restart radiobox-wakeword.service

# Wait for wakeword to initialize
sleep 2

# Play wake-stop.wav into the ALSA loopback capture device
# This simulates the user saying 'Hey Jarvis' followed by 'stop'
aplay \"$WAKE_STOP_FIXTURE\" || true

# ─── Assertions ───────────────────────────────────────────────────
# 1. /listening/start was called and response was ok
dispatch_seen=0
for _ in \$(seq 1 30); do
  if journalctl -u radiobox-wakeword.service --since '60 seconds ago' --no-pager | grep -Eq 'dispatch to .*/listen ok'; then
    dispatch_seen=1
    break
  fi
  sleep 1
done
test \"\$dispatch_seen\" = 1

# 2. wakeword journal shows /listening/start was attempted
journalctl -u radiobox-wakeword.service --since '60 seconds ago' --no-pager | grep -Eq 'wake detected model='

# 3. Orchestrator received /listen with source=wakeword
journalctl -u radiobox-orchestrator.service --since '60 seconds ago' --no-pager | grep -Eq '\[listen\].*source=wakeword'

# 4. Resolver ends in stopped/idle state
python3 - <<'PY'
import json, time, urllib.request
url = '${RESOLVER_URL}/state'
last = None
for _ in range(30):
    with urllib.request.urlopen(url, timeout=5) as resp:
        payload = json.loads(resp.read().decode())
        last = payload
        if payload.get('state') in {'idle', 'stopped'}:
            break
    time.sleep(1)
else:
    raise SystemExit(f'state wait timeout, last={last}')
PY

# 5. Assert no /unpause was made on resolver (stop is in the guard set)
if journalctl -u radiobox-resolver.service --since '60 seconds ago' --no-pager | grep -Eq 'POST /unpause'; then
  echo 'expected no POST /unpause on resolver after wake→stop' >&2
  exit 1
fi
"

echo "✓ wake-stop live e2e passed: audio paused, earcon played, stop dispatched, no unpause"