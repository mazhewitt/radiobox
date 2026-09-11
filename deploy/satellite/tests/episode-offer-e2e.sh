#!/usr/bin/env bash
#
# Live e2e for the heard-aware episode offer (openspec change
# `bbc-episode-navigation`, task 6.1 legs (b) and (c)). Drives the ORCHESTRATOR
# on the VM directly with curl from the laptop, the same way
# follow-up-clarify-e2e.sh does, and seeds the RESOLVER's episode memory over
# ssh so the "latest episode already heard" state is reproducible.
#
# Flow:
#   seed   reset /var/lib/radiobox/episode-memory.json, play the newest More or
#          Less episode by pid, seek to 95 %, stop  → the resolver now records
#          the latest as heard (max position ≥ 90 % of duration)
#   leg b  /listening/start → /listen "play more or less" (wakeword) → the
#          orchestrator must NOT play; it opens the yes/no offer window
#          ("You've already listened to the latest episode. Would you like me
#          to find one you haven't listened to?") → /listen "yes" (follow_up)
#          → the newest UNHEARD same-edition episode plays, named in the
#          confirmation
#   leg c  same window → /listen "nothing" (follow_up, a dismissal) → the
#          LATEST plays anyway (the window's dismissal fallback), no second window
#
# Leg (a) — part-heard latest resumes and says "from N minutes in" — is the
# text-path check in the change's tasks.md and is not repeated here because it
# needs no follow-up window (/say covers it).
#
# Gating mirrors the sibling scripts: skip 0 when no VM target is configured.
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
PROGRAMME_ID="b006qshd" # More or Less — the feed interleaves R4 / World Service / bonus editions

REQ_WAV="$SOUNDS/play-more-or-less.wav"
REPLY_YES="$SOUNDS/followup-yes.wav"
REPLY_NO="$SOUNDS/followup-nothing.wav"
STOP_WAV="$SOUNDS/stop.wav"
for f in "$REQ_WAV" "$REPLY_YES" "$REPLY_NO" "$STOP_WAV"; do
  [[ -f "$f" ]] || { echo "skip: fixture missing: $f" >&2; exit 0; }
done

fail() { echo "✗ $*" >&2; exit 1; }
jget() { python3 -c 'import json,sys
d=json.load(sys.stdin); r=d.get("result") or {}
v=r
for k in sys.argv[1].split("."):
    v = (v or {}).get(k) if isinstance(v, dict) else None
print("" if v is None else v)' "$1"; }

# Everything resolver-side runs ON the VM (the resolver port is not published
# to the laptop); `run_remote` / `run_remote_root` come from deploy/lib/remote.sh.
resolver() { run_remote "curl -sS --max-time 30 $*"; }
R=http://127.0.0.1:3000

listen() { # <wav> <source> <epoch>  -> envelope JSON on stdout
  curl -sS --max-time 90 -X POST "$ORCH/listen" \
    -F "file=@$1" -F "source=$2" -F "epoch=$3" \
    -F capture_ms=4000 -F wake_confidence=0.0 -F wake_model=hey_jarvis
}
stop_playback() { listen "$STOP_WAV" wakeword 0 >/dev/null 2>&1 || true; }
trap stop_playback EXIT

OLLAMA_URL="${RADIOBOX_OLLAMA_URL:-http://127.0.0.1:11434}"
INTENT_MODEL="${RADIOBOX_INTENT_MODEL:-gemma4:e4b-nvfp4}"
flush_intent_model() {
  curl -s --max-time 15 "$OLLAMA_URL/api/chat" \
    -d "{\"model\":\"$INTENT_MODEL\",\"messages\":[],\"keep_alive\":0}" >/dev/null 2>&1 || true
  sleep 1
}

echo "→ seed: reset episode memory, play the newest More or Less by pid, seek 95 %, stop"
stop_playback
run_remote_root "echo '{}' > /var/lib/radiobox/episode-memory.json && systemctl restart radiobox-resolver"
sleep 12
LISTING="$(resolver "$R/programmes/$PROGRAMME_ID/episodes")"
LATEST="$(echo "$LISTING" | python3 -c 'import json,sys; print(json.load(sys.stdin)["episodes"][0]["episode_pid"])')"
DURATION="$(echo "$LISTING" | python3 -c 'import json,sys; print(int(json.load(sys.stdin)["episodes"][0]["duration_s"]))')"
[[ -n "$LATEST" && "$DURATION" -gt 0 ]] || fail "could not read the newest episode from the listing: $LISTING"
resolver "-X POST $R/play/chosen -H 'content-type: application/json' -d '{\"programme_id\":\"$PROGRAMME_ID\",\"title\":\"More or Less\",\"href\":\"/sounds/brand/$PROGRAMME_ID\",\"source\":\"tier1\",\"episode_pid\":\"$LATEST\"}'" >/dev/null
sleep 4
resolver "-X POST $R/seek -H 'content-type: application/json' -d '{\"position_s\":$(( DURATION * 95 / 100 ))}'" >/dev/null
sleep 3
resolver "-X POST $R/stop" >/dev/null
sleep 1
HEARD="$(resolver "$R/programmes/$PROGRAMME_ID/episodes" | python3 -c 'import json,sys; print(json.load(sys.stdin)["episodes"][0]["heard"])')"
[[ "$HEARD" == "True" ]] || fail "seed did not mark the latest ($LATEST) heard"
EXPECTED_OFFER="$(resolver "$R/programmes/$PROGRAMME_ID/episodes?edition_of=$LATEST" \
  | python3 -c 'import json,sys; es=[e for e in json.load(sys.stdin)["episodes"] if not e["heard"]]; print(es[0]["episode_pid"] if es else "")')"
[[ -n "$EXPECTED_OFFER" ]] || fail "no unheard same-edition episode to offer"
echo "  ✓ latest=$LATEST heard; expected offer=$EXPECTED_OFFER"

echo "→ leg (b): 'play more or less' asks instead of replaying; 'yes' plays the offered episode"
flush_intent_model
EP="$(curl -fsS --max-time 15 -X POST "$ORCH/listening/start" \
      | python3 -c 'import json,sys;print(json.load(sys.stdin)["result"]["epoch"])')"
RESP="$(listen "$REQ_WAV" wakeword "$EP")"
[[ "$(echo "$RESP" | jget expecting_followup)" == "True" ]] || fail "no offer window opened; got: $RESP"
[[ "$(echo "$RESP" | jget state)" != "playing" ]] || fail "the heard latest was replayed instead of asking; got: $RESP"
STATE="$(resolver "$R/state")"
[[ "$(echo "$STATE" | python3 -c 'import json,sys; print(json.load(sys.stdin)["state"])')" != "playing" ]] \
  || fail "resolver is playing before the answer; state: $STATE"
echo "  ✓ window opened (window_ms=$(echo "$RESP" | jget followup_window_ms)), nothing playing"
flush_intent_model
R2="$(listen "$REPLY_YES" follow_up "$EP")"
[[ "$(echo "$R2" | jget state)" == "playing" ]] || fail "'yes' did not play; got: $R2"
[[ "$(echo "$R2" | jget episode_pid)" == "$EXPECTED_OFFER" ]] \
  || fail "'yes' played $(echo "$R2" | jget episode_pid), expected the offered $EXPECTED_OFFER; got: $R2"
[[ -z "$(echo "$R2" | jget expecting_followup)" ]] || fail "one-hop violated: the answer re-opened a window; got: $R2"
echo "  ✓ 'yes' played the offered episode $EXPECTED_OFFER: $(echo "$R2" | jget spoken_confirmation)"
stop_playback

echo "→ leg (c): same question; a dismissal plays the latest anyway"
flush_intent_model
EP="$(curl -fsS --max-time 15 -X POST "$ORCH/listening/start" \
      | python3 -c 'import json,sys;print(json.load(sys.stdin)["result"]["epoch"])')"
RESP="$(listen "$REQ_WAV" wakeword "$EP")"
[[ "$(echo "$RESP" | jget expecting_followup)" == "True" ]] || fail "no offer window opened on the second run; got: $RESP"
R3="$(listen "$REPLY_NO" follow_up "$EP")"
[[ "$(echo "$R3" | jget state)" == "playing" ]] || fail "'no' did not play the latest; got: $R3"
[[ "$(echo "$R3" | jget episode_pid)" == "$LATEST" ]] \
  || fail "'no' played $(echo "$R3" | jget episode_pid), expected the latest $LATEST; got: $R3"
[[ -z "$(echo "$R3" | jget expecting_followup)" ]] || fail "'no' left a window open; got: $R3"
echo "  ✓ 'no' played the latest $LATEST anyway, window closed"
stop_playback

echo "✓ episode-offer e2e passed (legs b and c)"
