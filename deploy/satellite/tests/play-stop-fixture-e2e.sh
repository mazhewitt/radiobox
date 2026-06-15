#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
PLAY_WAV_LOCAL="$REPO_ROOT/sounds/play-desert-island-discs.wav"
STOP_WAV_LOCAL="$REPO_ROOT/sounds/stop.wav"
PLAY_WAV_REMOTE="/tmp/radiobox-play-desert-island-discs.wav"
STOP_WAV_REMOTE="/tmp/radiobox-stop.wav"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"

if ! vm_target_is_configured; then
  echo "skip: no deployment target configured — set VM_INSTANCE_NAME for Lima or VM_HOST/VM_USER for SSH" >&2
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

load_vm_target_from_env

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
assert d.get('tool') == 'play_audio', d
result = d.get('result') or {}
state = result.get('state')
# 'title' is the now-playing EPISODE (e.g. \"David Morrissey, actor\"); the
# requested PROGRAMME name is in 'programme'. Match either so the assertion
# tracks \"played the right programme\", not a specific episode of the day.
haystack = f\"{result.get('programme') or ''} {result.get('title') or ''}\".lower()
assert state == 'playing', d
assert 'desert island' in haystack, d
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
