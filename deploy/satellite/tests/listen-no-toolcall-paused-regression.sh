#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
PROBE_WAV_LOCAL="$REPO_ROOT/sounds/play-desert-island-discs.wav"
PROBE_WAV_REMOTE="/tmp/radiobox-no-toolcall-probe.wav"
STUB_PORT="${RADIOBOX_TEST_OLLAMA_STUB_PORT:-18114}"
STUB_URL="http://127.0.0.1:${STUB_PORT}"
STUB_SCRIPT="/tmp/radiobox-ollama-prose-stub.py"
STUB_LOG="/tmp/radiobox-ollama-prose-stub.log"
STUB_PID_FILE="/tmp/radiobox-ollama-prose-stub.pid"
ORCHESTRATOR_ENV="/etc/radiobox/orchestrator.env"
ORCHESTRATOR_ENV_BAK="/tmp/radiobox-orchestrator.env.bak"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"

if ! vm_target_is_configured; then
  echo "skip: no deployment target configured — set VM_INSTANCE_NAME for Lima or VM_HOST/VM_USER for SSH" >&2
  exit 0
fi

if [[ ! -f "$PROBE_WAV_LOCAL" ]]; then
  echo "skip: missing local fixture $PROBE_WAV_LOCAL" >&2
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

cleanup_remote_fixture() {
  run_remote_root "rm -f '$PROBE_WAV_REMOTE'" >/dev/null 2>&1 || true
}

restore_orchestrator_env() {
  run_remote_root "
set +e
if [[ -f '$ORCHESTRATOR_ENV_BAK' ]]; then
  cp '$ORCHESTRATOR_ENV_BAK' '$ORCHESTRATOR_ENV'
  rm -f '$ORCHESTRATOR_ENV_BAK'
  systemctl restart radiobox-orchestrator.service >/dev/null 2>&1 || true
fi
if [[ -f '$STUB_PID_FILE' ]]; then
  kill \"\$(cat '$STUB_PID_FILE')\" >/dev/null 2>&1 || true
  rm -f '$STUB_PID_FILE'
fi
rm -f '$STUB_SCRIPT' '$STUB_LOG'
" >/dev/null 2>&1 || true
}

emit_diagnostics() {
  echo "--- diagnostics: resolver state ---" >&2
  run_remote_root "curl -fsS --max-time 5 '$RESOLVER_URL/state' || true" >&2 || true

  echo "--- diagnostics: orchestrator health ---" >&2
  run_remote_root "curl -fsS --max-time 5 '$ORCHESTRATOR_URL/health' || true" >&2 || true

  echo "--- diagnostics: orchestrator journal ---" >&2
  run_remote_root "journalctl -u radiobox-orchestrator.service -n 120 --no-pager || true" >&2 || true

  echo "--- diagnostics: resolver journal ---" >&2
  run_remote_root "journalctl -u radiobox-resolver.service -n 120 --no-pager || true" >&2 || true

  echo "--- diagnostics: stub log ---" >&2
  run_remote_root "cat '$STUB_LOG' 2>/dev/null || true" >&2 || true
}

on_exit() {
  local rc=$?
  if [[ $rc -ne 0 ]]; then
    emit_diagnostics
  fi
  restore_orchestrator_env
  cleanup_remote_fixture
  best_effort_remote_stop_playback "$RESOLVER_URL"
}
trap on_exit EXIT

best_effort_remote_stop_playback "$RESOLVER_URL"

echo "→ starting live radio playback via MCP tool"
run_remote_root "
set -euo pipefail
resp=\"\$(curl -fsS --max-time 60 -H 'content-type: application/json' -d '{\"station\":\"Radio 4\",\"heard_text\":\"play radio 4\"}' '$ORCHESTRATOR_URL/mcp/tools/play_live_radio')\"
python3 - \"\$resp\" <<'PY'
import json
import sys

d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
result = d.get('result') or {}
assert result.get('state') == 'playing', d
PY
"

echo "→ waiting for resolver state=playing"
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

echo "→ swapping orchestrator to a prose-only Ollama stub"
run_remote_root "
set -euo pipefail
cat > '$STUB_SCRIPT' <<'PY'
import json
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = int(os.environ.get('RADIOBOX_STUB_PORT', '18114'))


class Handler(BaseHTTPRequestHandler):
    def log_message(self, fmt, *args):
        return

    def _send(self, payload, status=200):
        body = json.dumps(payload).encode()
        self.send_response(status)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path == '/api/tags':
            self._send({'models': []})
        else:
            self._send({'error': 'not found'}, 404)

    def do_POST(self):
        length = int(self.headers.get('Content-Length', '0') or 0)
        if length:
            self.rfile.read(length)
        if self.path == '/api/tags':
            self._send({'models': []})
        elif self.path == '/v1/chat/completions':
            self._send({
                'choices': [
                    {
                        'message': {
                            'role': 'assistant',
                            'content': 'Sorry, I didn\'t understand that.'
                        }
                    }
                ]
            })
        else:
            self._send({'error': 'not found'}, 404)


HTTPServer(('127.0.0.1', PORT), Handler).serve_forever()
PY
if [[ -f '$STUB_PID_FILE' ]]; then
  kill \"\$(cat '$STUB_PID_FILE')\" >/dev/null 2>&1 || true
  rm -f '$STUB_PID_FILE'
fi
RADIOBOX_STUB_PORT='$STUB_PORT' nohup python3 '$STUB_SCRIPT' >'$STUB_LOG' 2>&1 &
echo \$! > '$STUB_PID_FILE'
cp '$ORCHESTRATOR_ENV' '$ORCHESTRATOR_ENV_BAK'
RADIOBOX_STUB_URL='$STUB_URL' RADIOBOX_ORCH_ENV='$ORCHESTRATOR_ENV' python3 - <<'PY'
import os
from pathlib import Path

path = Path(os.environ['RADIOBOX_ORCH_ENV'])
stub_url = os.environ['RADIOBOX_STUB_URL']
lines = path.read_text().splitlines()
rendered = []
replaced = False
for line in lines:
    if line.startswith('OLLAMA_BASE_URL='):
        rendered.append(f'OLLAMA_BASE_URL={stub_url}')
        replaced = True
    else:
        rendered.append(line)
if not replaced:
    rendered.append(f'OLLAMA_BASE_URL={stub_url}')
path.write_text('\n'.join(rendered) + '\n')
PY
systemctl restart radiobox-orchestrator.service
for _ in \$(seq 1 30); do
  if curl -fsS --max-time 2 '$STUB_URL/api/tags' >/dev/null 2>&1 && curl -fsS --max-time 5 '$ORCHESTRATOR_URL/health' >/dev/null 2>&1; then
    exit 0
  fi
  sleep 1
done
echo 'timed out waiting for stubbed orchestrator restart' >&2
exit 1
"

echo "→ pausing playback via /listening/start"
run_remote_root "
set -euo pipefail
resp=\"\$(curl -fsS --max-time 30 -X POST '$ORCHESTRATOR_URL/listening/start')\"
python3 - \"\$resp\" <<'PY'
import json
import sys

d = json.loads(sys.argv[1])
assert d.get('ok') is True, d
assert (d.get('result') or {}).get('paused') is True, d
PY
"

echo "→ sending /listen with source=wakeword against the stubbed voice backend"
stage_fixture "$PROBE_WAV_LOCAL" "$PROBE_WAV_REMOTE"
run_remote_root "
set -euo pipefail
listen_body='/tmp/radiobox-no-toolcall-listen.json'
listen_status=\"\$(curl -sS --max-time 120 -o \"\$listen_body\" -w '%{http_code}' -F 'file=@$PROBE_WAV_REMOTE;type=audio/wav' -F 'source=wakeword' -F 'capture_ms=4000' '$ORCHESTRATOR_URL/listen')\"
resolver_state=\"\$(curl -fsS --max-time 10 '$RESOLVER_URL/state')\"
python3 - \"\$listen_status\" \"\$listen_body\" \"\$resolver_state\" <<'PY'
import json
import pathlib
import sys

status = int(sys.argv[1])
body = json.loads(pathlib.Path(sys.argv[2]).read_text())
state = json.loads(sys.argv[3])
message = (body.get('error') or {}).get('message', '')
tts = (body.get('result') or {}).get('tts') or {}

bug_reproduced = (
    status == 500
    and body.get('tool') is None
    and (body.get('error') or {}).get('kind') == 'internal'
    and 'model did not pick any tool' in message
    and tts.get('success') is True
    and state.get('state') == 'paused'
)

if bug_reproduced:
    print('reproduced regression: /listening/start paused playback, /listen failed with NoToolCall/internal error, and resolver stayed paused')
    sys.exit(1)

print('regression not observed')
print(json.dumps({'status': status, 'body': body, 'state': state}, indent=2))
PY
"

echo "✓ no pause-leak regression observed"