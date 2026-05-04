#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env}"
PLAY_WAV_LOCAL="$REPO_ROOT/sounds/play-desert-island-discs.wav"
PLAY_WAV_REMOTE="/tmp/radiobox-play-desert-island-discs.wav"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"

if [[ ! -f "$ENV_FILE" ]]; then
  echo "skip: $ENV_FILE missing — set up the satellite env before running this test" >&2
  exit 0
fi

if [[ ! -f "$PLAY_WAV_LOCAL" ]]; then
  echo "skip: missing local fixture $PLAY_WAV_LOCAL" >&2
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
WAKE_MODEL="${RADIOBOX_WAKE_MODEL:-hey_jarvis}"
WAKE_CAPTURE_MS="${RADIOBOX_WAKE_CAPTURE_MS:-4000}"
WAKE_CONFIDENCE="${RADIOBOX_WAKE_CONFIDENCE:-0.5}"
WAKE_STOP_FIXTURE_PATH="${RADIOBOX_WAKE_STOP_FIXTURE_PATH:-/opt/radiobox/fixtures/wake-stop.wav}"

stage_fixture() {
  local source_path="$1"
  local guest_path="$2"
  copy_guest_env_file "$source_path" "$guest_path" root
}

cleanup_remote_fixtures() {
  run_remote_root "rm -f '$PLAY_WAV_REMOTE'" >/dev/null 2>&1 || true
}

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
  cleanup_remote_fixtures
  best_effort_remote_stop_playback "$RESOLVER_URL"
}
trap on_exit EXIT

best_effort_remote_stop_playback "$RESOLVER_URL"

if ! run_remote_root "test -f '$WAKE_STOP_FIXTURE_PATH'"; then
  echo "skip: wake-stop fixture missing on guest at $WAKE_STOP_FIXTURE_PATH" >&2
  exit 0
fi

echo "→ posting play command via /listen to start active playback"
stage_fixture "$PLAY_WAV_LOCAL" "$PLAY_WAV_REMOTE"
run_remote_root "
set -euo pipefail
resp=\"\$(curl -fsS --max-time 120 -F 'file=@$PLAY_WAV_REMOTE;type=audio/wav' -F 'source=cli' '$ORCHESTRATOR_URL/listen')\"
python3 - \"\$resp\" <<'PY'
import json
import sys

d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert d.get('tool') == 'play_podcast', d
result = d.get('result') or {}
assert result.get('state') == 'playing', d
PY
"

echo "→ waiting for resolver state=playing before wakeword stop"
run_remote_root "
set -euo pipefail
python3 - <<'PY'
import json
import time
import urllib.request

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

echo "→ switching wakeword service to stop fixture and asserting dispatch"
run_remote_root "
set -euo pipefail
cp /etc/radiobox/wakeword.env /tmp/radiobox-wakeword.env.bak
trap 'cp /tmp/radiobox-wakeword.env.bak /etc/radiobox/wakeword.env; systemctl restart radiobox-wakeword.service >/dev/null 2>&1 || true; rm -f /tmp/radiobox-wakeword.env.bak' EXIT
cat > /etc/radiobox/wakeword.env <<WAKEEOF
RADIOBOX_ORCHESTRATOR_URL=${ORCHESTRATOR_URL}
RADIOBOX_WAKE_MODEL=${WAKE_MODEL}
RADIOBOX_WAKE_CAPTURE_MS=${WAKE_CAPTURE_MS}
RADIOBOX_WAKE_CAPTURE_DEVICE=default
RADIOBOX_WAKE_INPUT=fixture
RADIOBOX_WAKE_FIXTURE_PATH=${WAKE_STOP_FIXTURE_PATH}
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_CONFIDENCE=${WAKE_CONFIDENCE}
WAKEEOF
journalctl --rotate >/dev/null 2>&1 || true
journalctl --vacuum-time=1s >/dev/null 2>&1 || true
systemctl restart radiobox-wakeword.service
dispatch_seen=0
for _ in \$(seq 1 45); do
  if journalctl -u radiobox-wakeword.service --since '60 seconds ago' --no-pager | grep -Eq 'dispatch to .*/listen ok'; then
    dispatch_seen=1
    break
  fi
  sleep 1
done
test \"\$dispatch_seen\" = 1
journalctl -u radiobox-wakeword.service --since '30 seconds ago' --no-pager | grep -Eq 'wake detected model='
journalctl -u radiobox-orchestrator.service --since '30 seconds ago' --no-pager | grep -Eq '\[listen\].*source=wakeword'
python3 - <<'PY'
import json
import time
import urllib.request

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
if podman top radiobox-resolver -eo pid,comm,args 2>/dev/null | grep -Eq '[m]pv'; then
  echo 'expected no active mpv process in radiobox-resolver after wakeword stop' >&2
  exit 1
fi
"

echo "✓ wakeword stop fixture e2e dispatched /listen and reached resolver non-playing state"
