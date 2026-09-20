#!/usr/bin/env bash
#
# End-to-end live-stream interruption + wake-stop test (gated on RADIOBOX_E2E_LIVE_AUDIO=1).
#
# 1. Starts live radio playback
# 2. Interrupts the active stream via /listening/start
# 3. Dispatches a wakeword-style stop WAV to /listen with source=wakeword
# 4. Asserts resolver ends stopped
# 5. Asserts no POST /unpause was made on resolver

set -euo pipefail

if [[ "${RADIOBOX_E2E_LIVE_AUDIO:-}" != "1" ]]; then
  echo "skip: RADIOBOX_E2E_LIVE_AUDIO=1 not set — set to 1 to run live audio E2E" >&2
  exit 0
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"

if ! vm_target_is_configured; then
  echo "skip: no deployment target configured — set VM_INSTANCE_NAME for Lima or VM_HOST/VM_USER for SSH" >&2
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
PLAY_RADIO4_WAV_LOCAL="$REPO_ROOT/sounds/play-radio-4.wav"
PLAY_RADIO4_WAV_REMOTE="/tmp/radiobox-play-radio4-live.wav"
WAKE_STOP_FIXTURE="$REPO_ROOT/sounds/wake-stop.wav"
WAKE_STOP_FIXTURE_REMOTE="/tmp/radiobox-wake-stop-live.wav"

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
  run_remote_root "rm -f '$PLAY_RADIO4_WAV_REMOTE' '$WAKE_STOP_FIXTURE_REMOTE'" >/dev/null 2>&1 || true
  best_effort_remote_stop_playback "$RESOLVER_URL"
}
trap on_exit EXIT

best_effort_remote_stop_playback "$RESOLVER_URL"

# ─── Start live radio playback ────────────────────────────────────
echo "→ posting play radio 4 command via /listen to start live playback"
copy_guest_env_file "$PLAY_RADIO4_WAV_LOCAL" "$PLAY_RADIO4_WAV_REMOTE" root
copy_guest_env_file "$WAKE_STOP_FIXTURE" "$WAKE_STOP_FIXTURE_REMOTE" root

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

# ─── Interrupt playback and dispatch wake-stop fixture ────────────
echo "→ interrupting playback and dispatching wake-stop fixture via /listen"
run_remote_root "
set -euo pipefail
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
listening_resp=\"\$(curl -fsS --max-time 10 -X POST '$ORCHESTRATOR_URL/listening/start')\"
python3 - \"\$listening_resp\" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert d.get('tool') == 'listening_start', d
result = d.get('result') or {}
assert result.get('paused') is True, d
assert result.get('state') == 'paused', d
PY
python3 - <<'PY'
import json, urllib.request
with urllib.request.urlopen('${RESOLVER_URL}/state', timeout=5) as resp:
    payload = json.loads(resp.read().decode())
assert payload.get('state') == 'paused', payload
PY

listen_resp=\"\$(curl -fsS --max-time 120 -F 'file=@$WAKE_STOP_FIXTURE_REMOTE;type=audio/wav' -F 'source=wakeword' '$ORCHESTRATOR_URL/listen')\"
python3 - \"\$listen_resp\" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert d.get('tool') == 'playback_control', d
result = d.get('result') or {}
assert result.get('action') == 'stop', d
playback = result.get('playback') or {}
assert playback.get('state') in {'idle', 'stopped'}, d
PY

# ─── Assertions ───────────────────────────────────────────────────
# 1. Resolver ends in stopped/idle state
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

# 2. Assert no /unpause was made on resolver (stop is in the guard set)
if journal_since -u radiobox-resolver.service | grep -F '"url":"/unpause"'; then
  echo 'expected no POST /unpause on resolver after wake→stop' >&2
  exit 1
fi
"

echo "✓ wake-stop live e2e passed: stream interrupted, stop dispatched, no unpause"