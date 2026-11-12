# shellcheck shell=bash
#
# Shared preamble + helpers for the satellite e2e shell tests in this
# directory. Not a test: the leading underscore keeps it out of test-all.sh's
# explicit per-file list and any *-e2e.sh glob. Each test keeps its own
# `set -euo pipefail` and sources this with
#   source "$(dirname "${BASH_SOURCE[0]}")/_e2e_lib.sh"
#
# On source: resolves SCRIPT_DIR / SATELLITE_DIR / REPO_ROOT, sources
# deploy/lib/remote.sh, and skips (exit 0) when no VM target is configured.
# Then, unless the test set `_E2E_DEFER_TARGET_LOAD=1` before sourcing (tests
# that run fixture checks first, or never load a target, call
# load_vm_target_from_env themselves), it loads the target and sets the
# ORCH / SOUNDS defaults.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"
# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/wakeword_env.sh"

if ! vm_target_is_configured; then
  echo "skip: no deployment target configured — set VM_HOST/VM_USER for SSH" >&2
  exit 0
fi

if [[ "${_E2E_DEFER_TARGET_LOAD:-}" != "1" ]]; then
  load_vm_target_from_env

  ORCH="${RADIOBOX_ORCHESTRATOR_URL:-http://${VM_HOST}:8080}"
  SOUNDS="$REPO_ROOT/sounds"
fi

fail() { echo "✗ $*" >&2; exit 1; }

# Extract a dotted key from a /listen envelope's `result` object (or "" if absent).
jget() { python3 -c 'import json,sys
d=json.load(sys.stdin); r=d.get("result") or {}
v=r
for k in sys.argv[1].split("."):
    v = (v or {}).get(k) if isinstance(v, dict) else None
print("" if v is None else v)' "$1"; }

# /listen is ASR-mandatory (post `remove-voice-intent-audio-path`): with no
# reachable ASR backend this round trip never sees a dispatch and fails with no
# diagnostic. verify.sh's Probe ZW6 skips here; so does this
# (.scratch/vm-test-suite-gaps/01-env-failures-misreport.md).
# Sets ASR_URL / asr_rc as globals, exactly as the inline block did.
e2e_require_asr() {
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
}

# Every leg's envelope passes through this before its own expectations: a live
# wake (the VM mic hearing the room) takes a new turn epoch and the in-flight
# turn reports tts.voice == "skipped_superseded" — an environment failure, not
# a code one, so name it instead of letting the leg's message misreport it
# (.scratch/vm-test-suite-gaps/04). No retry: a retry could hide a real bug.
e2e_assert_not_superseded() { # <envelope> <leg>
  if [[ "$(echo "$1" | jget tts.voice 2>/dev/null)" == "skipped_superseded" ]]; then
    fail "a live wake superseded this turn (environment, not code): $2"
  fi
}

listen() { # <wav> <source> <epoch>  -> envelope JSON on stdout
  curl -sS --max-time 90 -X POST "$ORCH/listen" \
    -F "file=@$1" -F "source=$2" -F "epoch=$3" \
    -F capture_ms=4000 -F wake_confidence=0.0 -F wake_model=hey_jarvis
}

# Everything resolver-side runs ON the VM (the resolver port is not published
# to the laptop); `run_remote` / `run_remote_root` come from deploy/lib/remote.sh.
resolver() { run_remote "curl -sS --max-time 30 $*"; }

stop_playback() { listen "$STOP_WAV" wakeword 0 >/dev/null 2>&1 || true; }
