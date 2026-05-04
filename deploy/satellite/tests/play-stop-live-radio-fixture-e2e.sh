#!/usr/bin/env bash
#
# Live-radio variant of play-stop-fixture-e2e: drives the orchestrator's
# /listen endpoint with the "Play Radio 1" wake-up clip, asserts the tool
# call resolves to play_live_radio for bbc_radio_one and reaches resolver
# state=playing, then issues the stop clip and asserts the resolver
# settles to idle/stopped with no leftover mpv process.
#
# This complements play-stop-fixture-e2e.sh (which exercises podcasts via
# Desert Island Discs) by covering the live-radio + tier2 HLS playback
# path that the wake-word fixture suite already touches but doesn't
# explicitly play-stop in one round trip.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
ENV_FILE="${ENV_FILE:-$REPO_ROOT/resolver/.env}"
PLAY_WAV_LOCAL="$REPO_ROOT/sounds/play-radio-1.wav"
STOP_WAV_LOCAL="$REPO_ROOT/sounds/stop.wav"
PLAY_WAV_REMOTE="/tmp/radiobox-play-radio-1.wav"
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
EXPECTED_STATION_ID="${RADIOBOX_LIVE_RADIO_EXPECTED_STATION_ID:-bbc_radio_one}"
# How long to keep the stream playing between the play and stop commands.
# Default is long enough that a developer running the suite hears the
# station (and any TTS announcement) actually come through speakers, while
# still being short enough not to dominate test wall time. Override to 0
# to skip the audible window.
LISTEN_SECS="${RADIOBOX_LIVE_RADIO_LISTEN_SECS:-8}"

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
python3 - \"\$resp\" '$EXPECTED_STATION_ID' <<'PY'
import json
import sys

payload = json.loads(sys.argv[1])
expected_station = sys.argv[2]
assert payload.get('ok') is True, payload
assert payload.get('tool') == 'play_live_radio', payload
result = payload.get('result') or {}
assert result.get('state') == 'playing', payload
assert result.get('station_id') == expected_station, payload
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

payload = json.loads(sys.argv[1])
assert payload.get('ok') is True, payload
assert payload.get('tool') == 'playback_control', payload
result = payload.get('result') or {}
assert result.get('action') == 'stop', payload
playback = result.get('playback') or {}
assert playback.get('state') in {'idle', 'stopped'}, payload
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

echo "→ posting 'play radio 1' command via /listen"
stage_fixture "$PLAY_WAV_LOCAL" "$PLAY_WAV_REMOTE"
stage_fixture "$STOP_WAV_LOCAL" "$STOP_WAV_REMOTE"
assert_play_response

echo "→ waiting for resolver state=playing"
wait_for_resolver_state "playing"

if [[ "$LISTEN_SECS" -gt 0 ]]; then
  echo "→ holding the stream for ${LISTEN_SECS}s so it is actually audible (set RADIOBOX_LIVE_RADIO_LISTEN_SECS=0 to skip)"
  sleep "$LISTEN_SECS"

  # Re-confirm we did not drop out of playing during the listen window.
  # tier2 HLS is normally rock solid, but a transient resolver/Gluetun
  # blip would otherwise be papered over by the immediate stop command.
  run_remote_root "
set -euo pipefail
curl -fsS --max-time 5 '$RESOLVER_URL/state' \
  | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get(\"state\") == \"playing\", d'
"
fi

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

echo "✓ play/stop live-radio fixture e2e reached resolver non-playing state and cleared mpv (station=$EXPECTED_STATION_ID)"
