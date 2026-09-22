#!/usr/bin/env bash
#
# Live real-Gemma e2e for the continued-conversation no-rewake follow-up window
# (continued-conversation-no-rewake, Group 11.2/11.3). This is the spot-check the
# offline matrix (Groups 9–10) can't cover: a REAL Gemma decider classifying a
# real-ASR reply, end-to-end through the orchestrator's follow-up resolver.
#
# Unlike the fixture-mode wake-loop e2e (which drives the satellite container),
# this drives the ORCHESTRATOR directly with curl from the laptop, uploading
# local reply WAVs. The satellite no-wake capture path itself is covered offline
# (satellite/tests/test_wakeword_follow_up.py); what only a live run exercises is
# the decider→classify→skill-redispatch chain with a non-deterministic Gemma. So
# we assert tolerantly (a class resolves the way its design intends), not
# cell-by-cell.
#
# Flow per case: POST /listening/start (open a conversation + epoch) → POST
# /listen with the vague "play the radio" request (source=wakeword) which BBC
# can't extract a tool call from, so the orchestrator opens a follow-up window →
# POST /listen with the reply (source=follow_up + the same epoch) → assert.
#
# Cases:
#   class 3  "BBC Radio 4"          → decider=command → BBC plays Radio 4
#   class 1  "nothing"              → dismissal pre-check → closed, nothing plays
#   class 4  "the cat sat on the mat" → decider=unrelated → discarded, window STAYS open
#   one-hop  a resolving reply's response never re-opens a window
#
# Gating mirrors the sibling fixture e2e scripts: skip 0 when no VM target is
# configured so CI without an attached deploy target never fails it.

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

ORCH="${RADIOBOX_ORCHESTRATOR_URL:-http://${VM_HOST}:8080}"
SOUNDS="$REPO_ROOT/sounds"
# Opens the window (NoToolCall extraction). Was clarify-play-the-radio.wav until
# 2026-07-27: "play the radio" is now a claim-phase shortcut for Radio 4
# (provider-routing-index-probe), so it resolves deterministically and can never
# open a window. This replacement is deliberately chosen to stay vague:
#   - no regex claim matches it (no bbc/station/spotify keyword, not the closed
#     "the radio"/"the news" vocabulary)
#   - it does not start with play/put on/stick on/listen to, so the catalog
#     index probe never fires on it either — which keeps it vague even after the
#     Spotify elimination default lands (search-improvements issue 07)
#   - it names no *specific* station, so the BBC skill asks "which station?"
#     rather than resolving one — which is what opens the window
#
# The exact wording was picked empirically against the VM, not by taste. Adding
# a leading "can you" breaks it: the model answers in prose instead of asking,
# which routes to no-route and no window. "Put something on" fails differently —
# the model reads "something" as a title and plays a search result. Both were
# recorded and rejected before this one:
#   "put a station on"          → clarify=true, expecting_followup=true   ✓
#   "can you put a station on"  → prose reply, no window                  ✗
#   "put something on"          → play_audio(programme="something")       ✗
REQ_WAV="$SOUNDS/clarify-put-a-station-on.wav"
REPLY_RADIO4="$SOUNDS/bbc-radio-4.wav"          # class 3
REPLY_NOTHING="$SOUNDS/followup-nothing.wav"    # class 1
REPLY_CROSS="$SOUNDS/followup-cross-talk.wav"   # class 4
STOP_WAV="$SOUNDS/stop.wav"

for f in "$REQ_WAV" "$REPLY_RADIO4" "$REPLY_NOTHING" "$REPLY_CROSS" "$STOP_WAV"; do
  [[ -f "$f" ]] || { echo "skip: fixture missing: $f" >&2; exit 0; }
done

fail() { echo "✗ $*" >&2; exit 1; }

# Extract a dotted key from a /listen envelope's `result` object (or "" if absent).
jget() { python3 -c 'import json,sys
d=json.load(sys.stdin); r=d.get("result") or {}
v=r
for k in sys.argv[1].split("."):
    v = (v or {}).get(k) if isinstance(v, dict) else None
print("" if v is None else v)' "$1"; }

listen() { # <wav> <source> <epoch>  -> envelope JSON on stdout
  curl -sS --max-time 90 -X POST "$ORCH/listen" \
    -F "file=@$1" -F "source=$2" -F "epoch=$3" \
    -F capture_ms=4000 -F wake_confidence=0.0 -F wake_model=hey_jarvis
}

stop_playback() { listen "$STOP_WAV" wakeword 0 >/dev/null 2>&1 || true; }

open_window() { # echoes the epoch; asserts the window opened
  local ep resp
  # Every window-opening turn runs from a fresh runner — two LLM calls of
  # accumulated state are enough to flip the borderline NoToolCall
  # extraction (see flush_intent_model's comment below).
  flush_intent_model
  ep="$(curl -fsS --max-time 15 -X POST "$ORCH/listening/start" \
        | python3 -c 'import json,sys;print(json.load(sys.stdin)["result"]["epoch"])')"
  resp="$(listen "$REQ_WAV" wakeword "$ep")"
  [[ "$(echo "$resp" | jget expecting_followup)" == "True" ]] \
    || fail "window did not open for the vague request; got: $resp"
  echo "$ep"
}

trap stop_playback EXIT
stop_playback

# Flush the intent model's session state before every borderline temp-0
# Gemma leg. Ollama's MLX runner gives cache-state-dependent completions:
# after a full suite's traffic the vague "play the radio" → NoToolCall
# extraction flips to play_live_radio(radio 1) and the window never opens,
# and (observed 2026-07-14) the follow-up DECIDER flips a valid "BBC
# Radio 4" reply from command → unrelated, discarding it (verified by
# exact-path A/B on 0.30.8 and 0.31.1 — see
# .scratch/archive/clarify-vague-request-ollama-0311/). Unloading the model
# (keep_alive:0) kills the runner and its KV cache; the next turn reloads
# it. So: flush before each window-opening turn AND again before each
# reply, so the decider also runs from a fresh runner. The reload fits
# inside the ~10 s follow-up window (model load ~1-2 s + tiny decider
# prompt). This script runs on the laptop, which is also the dev Ollama
# host.
OLLAMA_URL="${RADIOBOX_OLLAMA_URL:-http://127.0.0.1:11434}"
INTENT_MODEL="${RADIOBOX_INTENT_MODEL:-gemma4:e4b-nvfp4}"
flush_intent_model() {
  curl -s --max-time 15 "$OLLAMA_URL/api/chat" \
    -d "{\"model\":\"$INTENT_MODEL\",\"messages\":[],\"keep_alive\":0}" >/dev/null 2>&1 || true
  sleep 1
}
echo "→ class 3: vague request → window → 'BBC Radio 4' resolves and plays"
EP="$(open_window)"
flush_intent_model
R="$(listen "$REPLY_RADIO4" follow_up "$EP")"
[[ "$(echo "$R" | jget state)" == "playing" ]] || fail "class 3 did not reach state=playing; got: $R"
[[ -n "$(echo "$R" | jget station_id)" ]] || fail "class 3 did not resolve a station; got: $R"
# one-hop: the resolving reply must NOT itself re-open a window.
[[ -z "$(echo "$R" | jget expecting_followup)" ]] || fail "one-hop violated: class 3 reply re-opened a window; got: $R"
echo "  ✓ class 3 played station_id=$(echo "$R" | jget station_id), no second window"
stop_playback

echo "→ class 1: vague request → window → 'nothing' dismisses, nothing plays"
EP="$(open_window)"
flush_intent_model
R="$(listen "$REPLY_NOTHING" follow_up "$EP")"
[[ "$(echo "$R" | jget follow_up)" == "dismissed" ]] || fail "class 1 not dismissed; got: $R"
[[ "$(echo "$R" | jget state)" != "playing" ]] || fail "class 1 should not play; got: $R"
[[ -z "$(echo "$R" | jget expecting_followup)" ]] || fail "class 1 left a window open; got: $R"
echo "  ✓ class 1 dismissed, window closed, nothing played"

echo "→ class 4: vague request → window → cross-talk discarded, window STAYS open"
EP="$(open_window)"
flush_intent_model
R="$(listen "$REPLY_CROSS" follow_up "$EP")"
[[ "$(echo "$R" | jget follow_up)" == "discarded" ]] || fail "class 4 not discarded; got: $R"
[[ "$(echo "$R" | jget expecting_followup)" == "True" ]] || fail "class 4 closed the window (should stay open); got: $R"
[[ "$(echo "$R" | jget state)" != "playing" ]] || fail "class 4 should not play; got: $R"
echo "  ✓ class 4 discarded, window still open (window_ms=$(echo "$R" | jget followup_window_ms))"
# Close the still-open window so we don't leave a dangling duck for the next test.
listen "$REPLY_NOTHING" follow_up "$EP" >/dev/null 2>&1 || true

echo "✓ follow-up clarify real-Gemma e2e passed (classes 3, 1, 4 + one-hop)"
