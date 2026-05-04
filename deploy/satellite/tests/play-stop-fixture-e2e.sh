#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env}"
PLAY_WAV_LOCAL="$REPO_ROOT/sounds/play-desert-island-discs.wav"
STOP_WAV_LOCAL="$REPO_ROOT/sounds/stop.wav"
PLAY_WAV_REMOTE="/tmp/radiobox-play-desert-island-discs.wav"
STOP_WAV_REMOTE="/tmp/radiobox-stop.wav"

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

if [[ ! -f "$STOP_WAV_LOCAL" ]]; then
  echo "skip: missing local fixture $STOP_WAV_LOCAL" >&2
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

stage_fixture() {
  local source_path="$1"
  local guest_path="$2"
  copy_guest_env_file "$source_path" "$guest_path" root
}

cleanup_remote_fixtures() {
  run_remote_root "rm -f '$PLAY_WAV_REMOTE' '$STOP_WAV_REMOTE'" >/dev/null 2>&1 || true
}

emit_diagnostics() {
  echo "--- diagnostics: resolver state ---" >&2
  run_remote_root "curl -fsS --max-time 5 '$RESOLVER_URL/state' || true" >&2 || true

  echo "--- diagnostics: orchestrator journal ---" >&2
  run_remote_root "journalctl -u radiobox-orchestrator.service -n 120 --no-pager || true" >&2 || true

  echo "--- diagnostics: resolver journal ---" >&2
  run_remote_root "journalctl -u radiobox-resolver.service -n 120 --no-pager || true" >&2 || true

  echo "--- diagnostics: host mpv processes ---" >&2
  run_remote_root "pgrep -af mpv || true" >&2 || true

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

assert_play_response() {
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
podcast_id = result.get('podcast_id')
state = result.get('state')
title = result.get('title') or ''
assert state == 'playing', d
assert (podcast_id == 'b006qnmr') or ('desert island' in title.lower()), d
PY
"
}

assert_stop_response() {
  run_remote_root "
set -euo pipefail
resp=\"\$(curl -fsS --max-time 120 -F 'file=@$STOP_WAV_REMOTE;type=audio/wav' -F 'source=cli' '$ORCHESTRATOR_URL/listen')\"
python3 - \"\$resp\" <<'PY'
import json
import sys

d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert d.get('tool') == 'playback_control', d
result = d.get('result') or {}
action = result.get('action')
playback = result.get('playback') or {}
assert action == 'stop', d
assert playback.get('state') in {'idle', 'stopped'}, d
PY
"
}

wait_for_resolver_state() {
  local wanted="$1"
  run_remote_root "
set -euo pipefail
python3 - <<'PY'
import json
import time
import urllib.request

url = '$RESOLVER_URL/state'
wanted = '$wanted'.split(',')
last = None
for _ in range(30):
    try:
        with urllib.request.urlopen(url, timeout=5) as resp:
            payload = json.loads(resp.read().decode())
            last = payload
            if payload.get('state') in wanted:
                break
    except Exception:
        pass
    time.sleep(1)
else:
    raise SystemExit(f'state wait timeout, last={last}')
PY
"
}

echo "→ posting play command via /listen"
stage_fixture "$PLAY_WAV_LOCAL" "$PLAY_WAV_REMOTE"
stage_fixture "$STOP_WAV_LOCAL" "$STOP_WAV_REMOTE"
assert_play_response

echo "→ waiting for resolver state=playing"
wait_for_resolver_state "playing"

echo "→ posting stop command via /listen"
assert_stop_response

echo "→ waiting for resolver state=idle|stopped"
wait_for_resolver_state "idle,stopped"

echo "→ asserting no active mpv process in resolver container"
run_remote_root "
set -euo pipefail
if podman top radiobox-resolver -eo pid,comm,args 2>/dev/null | grep -Eq '[m]pv'; then
  echo 'expected no active mpv process in radiobox-resolver after stop' >&2
  exit 1
fi
"

echo "✓ play/stop fixture e2e reached resolver non-playing state and cleared mpv"
