#!/usr/bin/env bash
#
# Live e2e for episode stepping (openspec change `bbc-episode-stepping`, task
# 6.1). Drives the ORCHESTRATOR on the VM directly with curl from the laptop,
# the same way episode-offer-e2e.sh does, and seeds the RESOLVER's episode
# memory over ssh so the stepping cursor is reproducible.
#
# Flow:
#   seed   reset /var/lib/radiobox/episode-memory.json, play the newest More
#          or Less episode by pid, stop  → the listing's `last_played_at`
#          cursor is the newest episode and nothing is marked heard (no seek,
#          so the heard-aware offer of change 01 stays out of the way)
#   leg a  /say "play the previous more or less" → the SECOND same-edition
#          listing item plays (resolver /state.episode_pid) and the spoken
#          confirmation names its title
#   leg b  voice "play the one before" (the bare-phrase claim, no LLM) →
#          the THIRD same-edition item; the cursor came from leg (a)'s play
#   leg c  cursor back on the newest; voice "play the next more or less" →
#          no play, a yes/no window ("That's the newest one. The one before
#          is <title>, shall I play it?") → "yes" plays the item BEFORE the
#          newest (the second same-edition item)
#
# Leg (c) is deliberately NOT driven through /say: `Channel::Say` returns
# false from `can_open_follow_up_window` (crates/radiobox-orchestrator/src/
# skills/mod.rs:187), so on /say the BeforeNewest ask degrades to a refusal
# by design. Only the voice channel has a window primitive.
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

ONE_BEFORE_WAV="$SOUNDS/play-the-one-before.wav"
NEXT_WAV="$SOUNDS/play-the-next-more-or-less.wav"
REPLY_YES="$SOUNDS/followup-yes.wav"
STOP_WAV="$SOUNDS/stop.wav"
for f in "$ONE_BEFORE_WAV" "$NEXT_WAV" "$REPLY_YES" "$STOP_WAV"; do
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
say() { # <text> -> envelope JSON on stdout
  curl -sS --max-time 90 -X POST "$ORCH/say" \
    -H 'content-type: application/json' \
    --data "$(python3 -c 'import json,sys; print(json.dumps({"text": sys.argv[1]}))' "$1")"
}
start_window() { # -> epoch
  curl -fsS --max-time 15 -X POST "$ORCH/listening/start" \
    | python3 -c 'import json,sys;print(json.load(sys.stdin)["result"]["epoch"])'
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

state_field() { # <field> -> value of the resolver's /state
  resolver "$R/state" | python3 -c 'import json,sys; print(json.load(sys.stdin).get(sys.argv[1]) or "")' "$1"
}
# nth (1-based) episode of the newest item's EDITION — the same listing slice
# the orchestrator steps over (`?edition_of=<cursor>`).
edition_pid() { # <edition_of pid> <n>
  resolver "$R/programmes/$PROGRAMME_ID/episodes?edition_of=$1" \
    | python3 -c 'import json,sys
es=json.load(sys.stdin)["episodes"]; n=int(sys.argv[1])
print(es[n-1]["episode_pid"] if len(es) >= n else "")' "$2"
}
edition_title() { # <edition_of pid> <n>
  resolver "$R/programmes/$PROGRAMME_ID/episodes?edition_of=$1" \
    | python3 -c 'import json,sys
es=json.load(sys.stdin)["episodes"]; n=int(sys.argv[1])
print(es[n-1].get("title") or "" if len(es) >= n else "")' "$2"
}

play_newest_by_pid() {
  resolver "-X POST $R/play/chosen -H 'content-type: application/json' -d '{\"programme_id\":\"$PROGRAMME_ID\",\"title\":\"More or Less\",\"href\":\"/sounds/brand/$PROGRAMME_ID\",\"source\":\"tier1\",\"episode_pid\":\"$LATEST\"}'" >/dev/null
}

echo "→ seed: reset episode memory, play the newest More or Less by pid, stop"
stop_playback
run_remote_root "echo '{}' > /var/lib/radiobox/episode-memory.json && systemctl restart radiobox-resolver"
sleep 12
LISTING="$(resolver "$R/programmes/$PROGRAMME_ID/episodes")"
LATEST="$(echo "$LISTING" | python3 -c 'import json,sys; print(json.load(sys.stdin)["episodes"][0]["episode_pid"])')"
[[ -n "$LATEST" ]] || fail "could not read the newest episode from the listing: $LISTING"
play_newest_by_pid
sleep 4
resolver "-X POST $R/stop" >/dev/null
sleep 1

# The stepping targets, read from the SAME edition slice the orchestrator uses.
EP2="$(edition_pid "$LATEST" 2)"
EP3="$(edition_pid "$LATEST" 3)"
EP2_TITLE="$(edition_title "$LATEST" 2)"
EP3_TITLE="$(edition_title "$LATEST" 3)"
[[ -n "$EP2" && -n "$EP3" ]] || fail "need at least three same-edition episodes; got EP2='$EP2' EP3='$EP3'"
CURSOR="$(resolver "$R/programmes/$PROGRAMME_ID/episodes" \
  | python3 -c 'import json,sys; print(json.load(sys.stdin)["episodes"][0].get("last_played_at") or "")')"
[[ -n "$CURSOR" ]] || fail "seed did not record last_played_at on the newest ($LATEST)"
# Observed pids (recorded in openspec/changes/bbc-episode-stepping/tasks.md 6.1):
echo "  ✓ cursor=$LATEST (last_played_at=$CURSOR); previous=$EP2 ('$EP2_TITLE'); one-before-that=$EP3"

echo "→ leg (a): /say 'play the previous more or less' plays the second same-edition item"
RESP="$(say "play the previous more or less")"
[[ "$(echo "$RESP" | jget state)" == "playing" ]] || fail "the previous episode did not play; got: $RESP"
[[ "$(echo "$RESP" | jget episode_pid)" == "$EP2" ]] \
  || fail "/say played $(echo "$RESP" | jget episode_pid), expected the previous $EP2; got: $RESP"
PLAYING_PID="$(state_field episode_pid)"
[[ "$PLAYING_PID" == "$EP2" ]] || fail "resolver /state.episode_pid is '$PLAYING_PID', expected $EP2"
CONF="$(echo "$RESP" | jget spoken_confirmation)"
if [[ -n "$EP2_TITLE" ]]; then
  [[ "$CONF" == *"$EP2_TITLE"* ]] || fail "confirmation does not name the episode '$EP2_TITLE': $CONF"
fi
echo "  ✓ playing $EP2 — $CONF"

echo "→ leg (b): voice 'play the one before' steps again, to the third same-edition item"
flush_intent_model
EP="$(start_window)"
R2="$(listen "$ONE_BEFORE_WAV" wakeword "$EP")"
[[ "$(echo "$R2" | jget state)" == "playing" ]] || fail "'the one before' did not play; got: $R2"
[[ "$(echo "$R2" | jget episode_pid)" == "$EP3" ]] \
  || fail "'the one before' played $(echo "$R2" | jget episode_pid), expected $EP3; got: $R2"
PLAYING_PID="$(state_field episode_pid)"
[[ "$PLAYING_PID" == "$EP3" ]] || fail "resolver /state.episode_pid is '$PLAYING_PID', expected $EP3"
CONF2="$(echo "$R2" | jget spoken_confirmation)"
# The confirmation names the programme and the episode stepped TO. The
# episode stepped FROM must not appear: `last_bbc.station_or_title` holds the
# resolver envelope's title, which on Tier 1 is the EPISODE title, and the
# programme label lives separately in `last_bbc.programme_title`. Speaking the
# station_or_title would both misname the turn and, because the label is
# re-sent as the candidate title, drift one episode further on every step.
if [[ -n "$EP3_TITLE" ]]; then
  [[ "$CONF2" == *"$EP3_TITLE"* ]] || fail "confirmation does not name '$EP3_TITLE': $CONF2"
fi
if [[ -n "$EP2_TITLE" && "$EP2_TITLE" != "$EP3_TITLE" ]]; then
  [[ "$CONF2" != *"$EP2_TITLE"* ]] \
    || fail "confirmation names the episode it stepped FROM ('$EP2_TITLE'): $CONF2"
fi
echo "  ✓ playing $EP3 — $CONF2"
stop_playback

echo "→ leg (c): 'play the next more or less' on the newest asks; 'yes' plays the one before it"
# Put the cursor back on the newest: it is both the playing item (rule 1 of
# design D2) and the greatest last_played_at.
play_newest_by_pid
sleep 4
flush_intent_model
EP="$(start_window)"
R3="$(listen "$NEXT_WAV" wakeword "$EP")"
[[ "$(echo "$R3" | jget expecting_followup)" == "True" ]] || fail "no 'that's the newest one' window opened; got: $R3"
[[ "$(echo "$R3" | jget episode_pid)" != "$EP2" ]] || fail "the ask played instead of asking; got: $R3"
echo "  ✓ window opened (window_ms=$(echo "$R3" | jget followup_window_ms)): $(echo "$R3" | jget spoken_confirmation)"
flush_intent_model
R4="$(listen "$REPLY_YES" follow_up "$EP")"
[[ "$(echo "$R4" | jget state)" == "playing" ]] || fail "'yes' did not play; got: $R4"
[[ "$(echo "$R4" | jget episode_pid)" == "$EP2" ]] \
  || fail "'yes' played $(echo "$R4" | jget episode_pid), expected the one before the newest $EP2; got: $R4"
[[ -z "$(echo "$R4" | jget expecting_followup)" ]] || fail "one-hop violated: the answer re-opened a window; got: $R4"
PLAYING_PID="$(state_field episode_pid)"
[[ "$PLAYING_PID" == "$EP2" ]] || fail "resolver /state.episode_pid is '$PLAYING_PID', expected $EP2"
echo "  ✓ 'yes' played $EP2 — $(echo "$R4" | jget spoken_confirmation)"
stop_playback

echo "✓ episode-stepping e2e passed (legs a, b and c) — pids: newest=$LATEST previous=$EP2 before-that=$EP3"
