#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
PLAY_WAV_LOCAL="$REPO_ROOT/sounds/play-desert-island-discs.wav"
PLAY_WAV_REMOTE="/tmp/radiobox-play-desert-island-discs.wav"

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

load_vm_target_from_env

# /listen is ASR-mandatory (post `remove-voice-intent-audio-path`): with no
# reachable ASR backend this round trip never sees a dispatch and fails with no
# diagnostic. verify.sh's Probe ZW6 skips here; so does this
# (.scratch/vm-test-suite-gaps/01-env-failures-misreport.md).
ASR_URL="$(remote_asr_url || true)"
asr_rc=0
asr_reachable "$ASR_URL" || asr_rc=$?
if [[ $asr_rc -eq 2 ]]; then
  echo "skip: could not read RADIOBOX_ASR_URL from the guest (ssh failed or /etc/radiobox/orchestrator.env missing) — is ${VM_HOST:-the guest} up and deployed?" >&2
  exit 0
elif [[ $asr_rc -ne 0 ]]; then
  echo "skip: ASR unreachable at $ASR_URL — run 'make asr-server-dev' on the laptop" >&2
  exit 0
fi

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
assert d.get('tool') == 'play_audio', d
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
trap 'cp /tmp/radiobox-wakeword.env.bak /etc/radiobox/wakeword.env; systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1 || true; systemctl restart radiobox-wakeword.service >/dev/null 2>&1 || true; rm -f /tmp/radiobox-wakeword.env.bak' EXIT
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
# A slow container stop (SIGKILL after 10 s) plus the unit's own Restart=
# attempts can exhaust systemd's start-rate limit, making this restart fail
# with 'Start request repeated too quickly' — reset-failed first, retry once.
systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1 || true
if ! systemctl restart radiobox-wakeword.service; then
  sleep 5
  systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1 || true
  systemctl restart radiobox-wakeword.service
fi
dispatch_seen=0
for _ in \$(seq 1 45); do
  if journal_since -u radiobox-wakeword.service | grep -Eq 'dispatch to .*/listen ok'; then
    dispatch_seen=1
    break
  fi
  sleep 1
done
test \"\$dispatch_seen\" = 1
journal_since -u radiobox-wakeword.service | grep -Eq 'wake detected model='
journal_since -u radiobox-orchestrator.service | grep -Eq '\[listen\].*source=wakeword'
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
