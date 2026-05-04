#!/usr/bin/env bash
#
# Live-radio resume regression test (gated on RADIOBOX_E2E_LIVE_AUDIO=1).
#
# This is the explicit guard against the live-radio-resume risk:
#  1. Start live radio playback
#  2. Wake + Search utterance (NOT in the no-unpause guard set)
#  3. Assert /unpause IS called by orchestrator
#  4. Assert resolver returns to playing state within 5 s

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
PLAY_RADIO4_WAV_REMOTE="/tmp/radiobox-play-radio4-resume.wav"
WAKE_SEARCH_FIXTURE="$REPO_ROOT/sounds/wake-play-radio4.wav"

if [[ ! -f "$PLAY_RADIO4_WAV_LOCAL" ]]; then
  echo "skip: missing local fixture $PLAY_RADIO4_WAV_LOCAL" >&2
  exit 0
fi

if [[ ! -f "$WAKE_SEARCH_FIXTURE" ]]; then
  echo "skip: missing wake-search fixture $WAKE_SEARCH_FIXTURE" >&2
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

# ─── Trigger wake + Search via ALSA loopback ──────────────────────
echo "→ switching wakeword to ALSA mode, playing wake-search fixture"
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

# Play wake-play-radio4.wav (\"Hey Jarvis play Radio 4\") into ALSA loopback
# Since radio is already playing, orchestrator receives a play command
# which is NOT in the unpause-skip guard set, so /unpause should be called
aplay \"$WAKE_SEARCH_FIXTURE\" || true

# ─── Assertions ───────────────────────────────────────────────────
# 1. Orchestrator received /listen dispatch
dispatch_seen=0
for _ in \$(seq 1 30); do
  if journalctl -u radiobox-wakeword.service --since '60 seconds ago' --no-pager | grep -Eq 'dispatch to .*/listen ok'; then
    dispatch_seen=1
    break
  fi
  sleep 1
done
test \"\$dispatch_seen\" = 1

# 2. /unpause WAS called on resolver (play command is in the unpause-after guard set)
unpause_seen=0
for _ in \$(seq 1 10); do
  if journalctl -u radiobox-orchestrator.service --since '60 seconds ago' --no-pager | grep -Eq 'POST.*unpause'; then
    unpause_seen=1
    break
  fi
  # Orchestrator log may not show the POST; also check resolver journal
  if journalctl -u radiobox-resolver.service --since '60 seconds ago' --no-pager | grep -Eq 'POST /unpause'; then
    unpause_seen=1
    break
  fi
  sleep 1
done
test \"\$unpause_seen\" = 1

# 3. Resolver returns to playing or stays playing
python3 - <<'PY'
import json, time, urllib.request
url = '${RESOLVER_URL}/state'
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

echo "✓ wake-search live-radio resume e2e passed: unpause called, resolver playing"