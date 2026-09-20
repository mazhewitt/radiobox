#!/usr/bin/env bash
#
# End-to-end fixture round-trip for the wake-word loop (slice 9 task 5.2).
#
# Drives radiobox-wakeword.service in fixture mode on the deployed satellite
# guest, then asserts that:
#   - the orchestrator's /listen endpoint received a source=wakeword dispatch
#   - the resolver reports state=playing via the expected playback tier
#
# This is a more thorough check than verify.sh's Probe ZW4 in that it leaves
# clear pass/fail output and is runnable independently of full verification.
#
# Gating (task 5.3): the test is gated by explicit runtime target variables,
# which is the same gate every other deploy-side live-pipeline tool uses.
# When no deployment target is configured, the test exits 0 with a "skip:"
# message so CI without an attached deploy target never fails it.

set -euo pipefail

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

FIXTURE_PATH="${RADIOBOX_WAKE_VERIFY_FIXTURE_PATH:-${RADIOBOX_WAKE_FIXTURE_PATH:-/opt/radiobox/fixtures/wake-play-radio4.wav}}"
ORCHESTRATOR_URL="${RADIOBOX_ORCHESTRATOR_URL:-http://127.0.0.1:8080}"
RESOLVER_URL="${RADIOBOX_RESOLVER_URL:-http://127.0.0.1:3000}"
WAKE_MODEL="${RADIOBOX_WAKE_MODEL:-hey_jarvis}"
WAKE_CAPTURE_MS="${RADIOBOX_WAKE_CAPTURE_MS:-4000}"
WAKE_CONFIDENCE="${RADIOBOX_WAKE_CONFIDENCE:-0.5}"
EXPECTED_RESOLVER_SOURCE="${RADIOBOX_WAKE_EXPECTED_RESOLVER_SOURCE:-tier2}"

on_exit() {
  best_effort_remote_stop_playback "$RESOLVER_URL"
}
trap on_exit EXIT

best_effort_remote_stop_playback "$RESOLVER_URL"

echo "→ checking fixture exists on guest at $FIXTURE_PATH"
if ! run_remote_root "test -f '$FIXTURE_PATH'"; then
  echo "skip: fixture missing on guest at $FIXTURE_PATH — run ansible-playbook deploy/ansible/bootstrap.yml first" >&2
  exit 0
fi

echo "→ snapshotting wakeword.env, switching to fixture mode, restarting service"
run_remote_root "
set -euo pipefail
cp /etc/radiobox/wakeword.env /tmp/radiobox-wakeword.env.bak
trap 'cp /tmp/radiobox-wakeword.env.bak /etc/radiobox/wakeword.env; systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1 || true; systemctl restart radiobox-wakeword.service >/dev/null 2>&1 || true; rm -f /tmp/radiobox-wakeword.env.bak' EXIT
cat > /etc/radiobox/wakeword.env <<EOF
RADIOBOX_ORCHESTRATOR_URL=${ORCHESTRATOR_URL}
RADIOBOX_WAKE_MODEL=${WAKE_MODEL}
RADIOBOX_WAKE_CAPTURE_MS=${WAKE_CAPTURE_MS}
RADIOBOX_WAKE_CAPTURE_DEVICE=default
RADIOBOX_WAKE_INPUT=fixture
RADIOBOX_WAKE_FIXTURE_PATH=${FIXTURE_PATH}
RADIOBOX_WAKE_ENABLED=true
RADIOBOX_WAKE_CONFIDENCE=${WAKE_CONFIDENCE}
EOF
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
curl -fsS --max-time 10 ${RESOLVER_URL}/state \
  | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get(\"state\") == \"playing\" and d.get(\"source\") == \"${EXPECTED_RESOLVER_SOURCE}\", d'
"

echo "✓ Wake-word fixture round-trip reached resolver state=playing source=${EXPECTED_RESOLVER_SOURCE}"
