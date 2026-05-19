#!/usr/bin/env bash
#
# End-to-end test: false-wake (no-speech) releases the orchestrator's
# listen-window duck via /listening/cancel and audio resumes within 2 s.
#
# Per playback-intent-state-machine: when /listening/start ducks playback
# and the satellite gives up without dispatching /listen, the cancel POST
# must release the duck — without waiting for the 20 s watchdog.
#
# 1. Start live radio playback (BBC Radio 4)
# 2. Capture resolver state == "playing"
# 3. POST /listening/start (duck), capture `listen_token`
# 4. Assert resolver state == "paused"
# 5. POST /listening/cancel with the captured token (simulates the
#    satellite's no-speech bail without dispatching /listen)
# 6. Assert resolver state returns to "playing" within 2 s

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

ORCHESTRATOR_URL="${RADIOBOX_ORCHESTRATOR_URL:-http://127.0.0.1:8080}"
RESOLVER_URL="${RADIOBOX_RESOLVER_URL:-http://127.0.0.1:3000}"
PLAY_RADIO4_WAV_LOCAL="$REPO_ROOT/sounds/play-radio-4.wav"
PLAY_RADIO4_WAV_REMOTE="/tmp/radiobox-play-radio4-false-wake.wav"

if [[ ! -f "$PLAY_RADIO4_WAV_LOCAL" ]]; then
  echo "skip: missing local fixture $PLAY_RADIO4_WAV_LOCAL" >&2
  exit 0
fi

emit_diagnostics() {
  echo "--- diagnostics: resolver state ---" >&2
  run_remote_root "curl -fsS --max-time 5 '$RESOLVER_URL/state' || true" >&2 || true

  echo "--- diagnostics: orchestrator journal ---" >&2
  run_remote_root "journalctl -u radiobox-orchestrator.service -n 200 --no-pager || true" >&2 || true

  echo "--- diagnostics: resolver journal ---" >&2
  run_remote_root "journalctl -u radiobox-resolver.service -n 100 --no-pager || true" >&2 || true
}

on_exit() {
  local rc=$?
  if [[ $rc -ne 0 ]]; then
    emit_diagnostics
  fi
  run_remote_root "rm -f '$PLAY_RADIO4_WAV_REMOTE'" >/dev/null 2>&1 || true
  best_effort_remote_stop_playback "$RESOLVER_URL"
}
trap on_exit EXIT

best_effort_remote_stop_playback "$RESOLVER_URL"

# ─── Start live radio playback ────────────────────────────────────
echo "→ posting play radio 4 to start live playback"
copy_guest_env_file "$PLAY_RADIO4_WAV_LOCAL" "$PLAY_RADIO4_WAV_REMOTE" root

run_remote_root "
set -euo pipefail
resp=\"\$(curl -fsS --max-time 120 -F 'file=@$PLAY_RADIO4_WAV_REMOTE;type=audio/wav' -F 'source=cli' '$ORCHESTRATOR_URL/listen')\"
python3 - \"\$resp\" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert d.get('tool') == 'play_live_radio', d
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
        last = json.loads(resp.read().decode())
        if last.get('state') == 'playing':
            break
    time.sleep(1)
else:
    raise SystemExit(f'state wait timeout, last={last}')
PY
"

# ─── False wake: /listening/start ducks, then /listening/cancel ──
echo "→ POST /listening/start (simulating wake-word detection)"
run_remote_root "
set -euo pipefail
start_resp=\"\$(curl -fsS --max-time 10 -X POST '$ORCHESTRATOR_URL/listening/start')\"
echo \"\$start_resp\" > /tmp/false-wake-start.json
python3 - \"\$start_resp\" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
result = d.get('result') or {}
assert result.get('paused') is True, d
token = result.get('listen_token')
assert isinstance(token, int) and token > 0, f'expected listen_token, got {result!r}'
print(f'TOKEN={token}')
PY
token=\$(python3 -c \"import json; print(json.load(open('/tmp/false-wake-start.json'))['result']['listen_token'])\")

# Resolver should be paused now.
python3 - <<PY
import json, urllib.request
with urllib.request.urlopen('${RESOLVER_URL}/state', timeout=5) as resp:
    p = json.loads(resp.read().decode())
assert p.get('state') == 'paused', p
PY

# ─── Cancel — release the duck (no /listen was dispatched) ──────
echo \"→ POST /listening/cancel token=\$token\" >&2
cancel_resp=\"\$(curl -fsS --max-time 5 -X POST -H 'content-type: application/json' \\
  -d \"{\\\"token\\\":\$token}\" '$ORCHESTRATOR_URL/listening/cancel')\"
python3 - \"\$cancel_resp\" <<'PY'
import json, sys
d = json.loads(sys.argv[1])
# /listening/cancel returns 200 {} on success.
assert isinstance(d, dict), d
PY

# ─── Resume should fire within 2 s ──────────────────────────────
python3 - <<PY
import json, time, urllib.request
deadline = time.monotonic() + 2.0
last = None
while time.monotonic() < deadline:
    with urllib.request.urlopen('${RESOLVER_URL}/state', timeout=5) as resp:
        last = json.loads(resp.read().decode())
        if last.get('state') == 'playing':
            print('✓ resume fired within 2 s')
            break
    time.sleep(0.1)
else:
    raise SystemExit(f'audio did not resume within 2 s after /listening/cancel, last={last}')
PY
"

echo "✓ false-wake-resume e2e passed: cancel released the duck, audio resumed within 2 s"
