#!/usr/bin/env bash
#
# Live-radio interruption + replay regression test (gated on RADIOBOX_E2E_LIVE_AUDIO=1).
#
# This is the explicit guard against the interrupted-live-radio replay risk:
#  1. Start live radio playback
#  2. Interrupt the active stream via /listening/start
#  3. Dispatch a wakeword-style play WAV
#  4. Assert resolver returns to playing state after the replay command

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
PLAY_RADIO4_WAV_REMOTE="/tmp/radiobox-play-radio4-resume.wav"
WAKE_SEARCH_FIXTURE="$REPO_ROOT/sounds/wake-play-radio4.wav"
WAKE_SEARCH_FIXTURE_REMOTE="/tmp/radiobox-wake-play-radio4-live.wav"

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
  run_remote_root "rm -f '$PLAY_RADIO4_WAV_REMOTE' '$WAKE_SEARCH_FIXTURE_REMOTE'" >/dev/null 2>&1 || true
  best_effort_remote_stop_playback "$RESOLVER_URL"
}
trap on_exit EXIT

best_effort_remote_stop_playback "$RESOLVER_URL"

# ─── Start live radio playback ────────────────────────────────────
echo "→ posting play radio 4 command via /listen to start live playback"
copy_guest_env_file "$PLAY_RADIO4_WAV_LOCAL" "$PLAY_RADIO4_WAV_REMOTE" root
copy_guest_env_file "$WAKE_SEARCH_FIXTURE" "$WAKE_SEARCH_FIXTURE_REMOTE" root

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

# ─── Interrupt playback and dispatch wake-search fixture ──────────
echo "→ interrupting playback and dispatching wake-search fixture via /listen"
run_remote_root "
set -euo pipefail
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

listen_resp=\"\$(curl -fsS --max-time 120 -F 'file=@$WAKE_SEARCH_FIXTURE_REMOTE;type=audio/wav' -F 'source=wakeword' '$ORCHESTRATOR_URL/listen')\"
python3 - \"\$listen_resp\" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert d.get('tool') == 'play_live_radio', d
result = d.get('result') or {}
assert result.get('state') == 'playing', d
PY

# ─── Assertions ───────────────────────────────────────────────────
# Resolver returns to playing or stays playing after the replay command.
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

echo "✓ wake-search live-radio replay e2e passed: stream interrupted, replay dispatched, resolver playing"