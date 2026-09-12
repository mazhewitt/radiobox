#!/usr/bin/env bash
# Episode topic + spoken list e2e (openspec `bbc-episode-topic-and-list`).
#
# Three legs against the deployed VM stack, all on More or Less (b006qshd):
#   (a) /say "play the more or less about <a phrase unique in the cursor's
#       edition>" auto-plays that episode by pid and names it.
#   (b) voice "play the more or less about <a word shared by several titles
#       in the cursor's edition>" asks with up to three titles; voice "the
#       second one" plays the second candidate by pid. The utterance is
#       Piper-synthesised on the fly (the word changes with the feed), with
#       the same recipe as the committed fixtures; skipped (not failed) when
#       podman/ffmpeg are unavailable or no word is shared by two titles.
#   (c) voice "what other more or less episodes are there" speaks the three
#       newest unheard titles and opens a window; voice "the first one" plays
#       the first of them by pid.
# Every leg asserts the resolver's /state.episode_pid, not just the reply.
#
# Same seed as episode-stepping-e2e.sh: reset the episode memory, play the
# newest episode by pid, stop — so the cursor is the newest and every other
# entry is unheard.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$SATELLITE_DIR/../.." && pwd)"
source "$REPO_ROOT/deploy/lib/remote.sh"

if ! vm_target_is_configured; then
  echo "skip: no deployment target configured — set VM_INSTANCE_NAME for Lima or VM_HOST/VM_USER for SSH" >&2
  exit 0
fi
load_vm_target_from_env

ORCH="${RADIOBOX_ORCHESTRATOR_URL:-http://${VM_HOST}:8080}"
SOUNDS="$REPO_ROOT/sounds"
PROGRAMME_ID="b006qshd"

LIST_WAV="$SOUNDS/what-other-more-or-less-episodes-are-there.wav"
REPLY_FIRST="$SOUNDS/followup-the-first-one.wav"
REPLY_SECOND="$SOUNDS/followup-the-second-one.wav"
STOP_WAV="$SOUNDS/stop.wav"
for f in "$LIST_WAV" "$REPLY_FIRST" "$REPLY_SECOND" "$STOP_WAV"; do
  [[ -f "$f" ]] || { echo "skip: fixture missing: $f" >&2; exit 0; }
done

fail() { echo "✗ $*" >&2; exit 1; }
jget() { python3 -c 'import json,sys
d=json.load(sys.stdin); r=d.get("result") or {}
v=r
for k in sys.argv[1].split("."):
    v = (v or {}).get(k) if isinstance(v, dict) else None
print("" if v is None else v)' "$1"; }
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
BAKE_IMAGE="${RADIOBOX_BAKE_IMAGE:-radiobox-canned-bake:latest}"
synth_wav() { # <text> <out.wav> — same recipe as sounds/README.md's Piper fixtures
  local raw; raw="$(mktemp -t radiobox-topic-e2e.XXXXXX).wav"
  printf '%s\n' "$1" | podman run --rm -i --entrypoint sh "$BAKE_IMAGE" -c \
    "piper --model /piper/en_GB-northern_english_male-medium.onnx --output_file /tmp/o.wav \
     --noise_scale 0 --noise_w 0 --length_scale 1.0 >/dev/null 2>&1 && cat /tmp/o.wav" > "$raw" \
  && ffmpeg -loglevel error -y -i "$raw" -af "adelay=250|250,apad=pad_dur=0.3" -ar 16000 -ac 1 -sample_fmt s16 "$2"
  rm -f "$raw"
}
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

# The whole feed in the cursor's edition — what the topic path scores.
EDITION="$(resolver "'$R/programmes/$PROGRAMME_ID/episodes?edition_of=$LATEST&limit=2000'")"
EDITION_N="$(echo "$EDITION" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["episodes"]))')"
[[ "$EDITION_N" -ge 4 ]] || fail "need at least four same-edition episodes; got $EDITION_N"
# Re-read: `$LISTING` predates the seed play, and `last_played_at` is joined
# fresh from memory on every request.
CURSOR="$(resolver "$R/programmes/$PROGRAMME_ID/episodes" | python3 -c 'import json,sys; print(json.load(sys.stdin)["episodes"][0].get("last_played_at") or "")')"
[[ -n "$CURSOR" ]] || fail "seed did not record last_played_at on the newest ($LATEST)"
echo "  ✓ cursor=$LATEST (last_played_at=$CURSOR); $EDITION_N same-edition entries"

# leg (a) target: an unheard entry whose first three significant title words
# appear together in no OTHER entry's title/subtitle/description, so the
# scorer's answer is a confident Play of exactly that pid.
IFS=$'\t' read -r TARGET_PID TARGET_TITLE TOPIC <<<"$(echo "$EDITION" | python3 -c '
import json,re,sys
STOP={"a","an","the","and","or","of","to","in","on","is","are","it","for","with","at","by","from","how","why","what","do","does","did","be","was","were","we","you","this","that","as","its","our","your","than","more","less"}
eps=json.load(sys.stdin)["episodes"]
def toks(s): return [t for t in re.findall(r"[a-z0-9]+", (s or "").lower()) if t not in STOP]
def blob(e): return " ".join([e.get("title") or "", e.get("subtitle") or "", e.get("description") or ""]).lower()
for e in eps[1:]:
    if e.get("heard"): continue
    words=toks(e["title"])[:3]
    if len(words) < 3: continue
    others=[o for o in eps if o is not e and all(w in toks(blob(o)) for w in words)]
    if not others:
        print(e["episode_pid"], e["title"], " ".join(words), sep="\t"); break
')"
[[ -n "${TARGET_PID:-}" ]] || fail "no entry in the edition has a unique three-word title phrase"
echo "  ✓ leg (a) target: $TARGET_PID '$TARGET_TITLE' via topic '$TOPIC'"

echo "→ leg (a): /say 'play the more or less about $TOPIC' auto-plays $TARGET_PID and names it"
RESP="$(say "play the more or less about $TOPIC")"
[[ "$(echo "$RESP" | jget state)" == "playing" ]] || fail "the topic did not play; got: $RESP"
[[ "$(echo "$RESP" | jget episode_pid)" == "$TARGET_PID" ]] \
  || fail "/say played $(echo "$RESP" | jget episode_pid), expected $TARGET_PID; got: $RESP"
PLAYING_PID="$(state_field episode_pid)"
[[ "$PLAYING_PID" == "$TARGET_PID" ]] || fail "resolver /state.episode_pid is '$PLAYING_PID', expected $TARGET_PID"
CONF="$(echo "$RESP" | jget spoken_confirmation)"
[[ "$CONF" == *"$TARGET_TITLE"* ]] || fail "confirmation does not name '$TARGET_TITLE': $CONF"
echo "  ✓ playing $TARGET_PID — $CONF"
stop_playback

echo "→ leg (b): voice 'play the more or less about <shared word>' asks; 'the second one' plays the second candidate"
# The word that appears in the most titles of the cursor's edition (≥2): every
# title carrying it scores 1.0 for the one-token phrase, so the topic path
# must ASK with the top three rather than play.
AMBIG="$(echo "$EDITION" | python3 -c '
import json,re,sys,collections
STOP={"a","an","the","and","or","of","to","in","on","is","are","it","for","with","at","by","from","how","why","what","do","does","did","be","was","were","we","you","this","that","as","its","our","your","than","more","less","really","can","could","should","will","would","has","have","had","not","new","one","much","many","so","up","about"}
eps=json.load(sys.stdin)["episodes"]
c=collections.Counter()
for e in eps:
    for t in set(re.findall(r"[a-z]{4,}", (e.get("title") or "").lower())):
        if t not in STOP: c[t]+=1
best=[(n,t) for t,n in c.items() if n>=2]
print(sorted(best, key=lambda x:(-x[0], x[1]))[0][1] if best else "")')"
if [[ -z "$AMBIG" ]]; then
  echo "  ~ skip leg (b): no word is shared by two titles in the cursor's edition today"
elif ! command -v podman >/dev/null 2>&1 || ! command -v ffmpeg >/dev/null 2>&1; then
  echo "  ~ skip leg (b): podman/ffmpeg needed to synthesise the utterance"
else
  AMBIG_WAV="$(mktemp -t radiobox-topic-e2e-ambig.XXXXXX).wav"
  synth_wav "play the more or less about $AMBIG" "$AMBIG_WAV" || fail "could not synthesise the ambiguous utterance"
  echo "  ✓ ambiguous word '$AMBIG' synthesised to $(basename "$AMBIG_WAV")"
  flush_intent_model
  EP="$(start_window)"
  R2="$(listen "$AMBIG_WAV" wakeword "$EP")"
  rm -f "$AMBIG_WAV"
  [[ "$(echo "$R2" | jget expecting_followup)" == "True" ]] || fail "no 'I found a few' window opened for '$AMBIG'; got: $R2"
  [[ -z "$(echo "$R2" | jget episode_pid)" ]] || fail "the ambiguous topic played instead of asking; got: $R2"
  # The spoken question goes to TTS and is not echoed in the envelope; the
  # window's shape is: a pick_from clarification flagged as a topic ask.
  [[ "$(echo "$R2" | jget kind)" == "pick_from" ]] || fail "expected a pick_from window; got: $R2"
  [[ "$(echo "$R2" | jget topic_ask)" == "True" ]] || fail "window is not a topic ask; got: $R2"
  ASK="pick_from window, topic_ask=true ($(echo "$R2" | python3 -c 'import json,sys
c=(json.load(sys.stdin).get("result") or {}).get("candidates") or []
print(len(c), "candidates")'))"
  SECOND_ID="$(echo "$R2" | python3 -c 'import json,sys
c=(json.load(sys.stdin).get("result") or {}).get("candidates") or []
print(c[1]["id"] if len(c) > 1 else "")')"
  [[ -n "$SECOND_ID" ]] || fail "the window carries fewer than two candidates; got: $R2"
  SECOND_PID="${SECOND_ID##*-}"
  echo "  ✓ window opened: $ASK (second candidate $SECOND_PID)"
  flush_intent_model
  R3="$(listen "$REPLY_SECOND" follow_up "$EP")"
  [[ "$(echo "$R3" | jget state)" == "playing" ]] || fail "'the second one' did not play; got: $R3"
  [[ "$(echo "$R3" | jget episode_pid)" == "$SECOND_PID" ]] \
    || fail "'the second one' played $(echo "$R3" | jget episode_pid), expected $SECOND_PID; got: $R3"
  [[ -z "$(echo "$R3" | jget expecting_followup)" ]] || fail "one-hop violated: the answer re-opened a window; got: $R3"
  PLAYING_PID="$(state_field episode_pid)"
  [[ "$PLAYING_PID" == "$SECOND_PID" ]] || fail "resolver /state.episode_pid is '$PLAYING_PID', expected $SECOND_PID"
  echo "  ✓ 'the second one' played $SECOND_PID — $(echo "$R3" | jget spoken_confirmation)"
  stop_playback
fi

echo "→ leg (c): voice 'what other more or less episodes are there' lists three unheard; 'the first one' plays it"
# Expected: the three newest unheard entries of the cursor's edition, in
# listing order. The seed heard only the newest, but legs (a)/(b) may have
# played others — re-read the listing now.
read -r U1 U2 U3 <<<"$(resolver "'$R/programmes/$PROGRAMME_ID/episodes?edition_of=$LATEST'" | python3 -c 'import json,sys
u=[e["episode_pid"] for e in json.load(sys.stdin)["episodes"] if not e.get("heard")]
print(" ".join(u[:3]))')"
[[ -n "${U3:-}" ]] || fail "fewer than three unheard entries in the cursor's edition"
flush_intent_model
EP="$(start_window)"
R4="$(listen "$LIST_WAV" wakeword "$EP")"
[[ "$(echo "$R4" | jget expecting_followup)" == "True" ]] || fail "no list window opened; got: $R4"
[[ -z "$(echo "$R4" | jget episode_pid)" ]] || fail "the list request played something; got: $R4"
# The spoken list goes to TTS and is not echoed; assert the window's shape.
[[ "$(echo "$R4" | jget kind)" == "pick_from" ]] || fail "expected a pick_from window for the list; got: $R4"
LIST_SPOKEN="pick_from window with $(echo "$R4" | python3 -c 'import json,sys
c=(json.load(sys.stdin).get("result") or {}).get("candidates") or []
print(len(c))') candidates"
LIST_IDS="$(echo "$R4" | python3 -c 'import json,sys
c=(json.load(sys.stdin).get("result") or {}).get("candidates") or []
print(" ".join(x["id"].rsplit("-",1)[-1] for x in c))')"
[[ "$LIST_IDS" == "$U1 $U2 $U3" ]] || fail "list candidates '$LIST_IDS' != newest unheard '$U1 $U2 $U3'"
echo "  ✓ list window: $LIST_SPOKEN"
flush_intent_model
R5="$(listen "$REPLY_FIRST" follow_up "$EP")"
[[ "$(echo "$R5" | jget state)" == "playing" ]] || fail "'the first one' did not play; got: $R5"
[[ "$(echo "$R5" | jget episode_pid)" == "$U1" ]] \
  || fail "'the first one' played $(echo "$R5" | jget episode_pid), expected $U1; got: $R5"
[[ -z "$(echo "$R5" | jget expecting_followup)" ]] || fail "one-hop violated: the answer re-opened a window; got: $R5"
PLAYING_PID="$(state_field episode_pid)"
[[ "$PLAYING_PID" == "$U1" ]] || fail "resolver /state.episode_pid is '$PLAYING_PID', expected $U1"
echo "  ✓ 'the first one' played $U1 — $(echo "$R5" | jget spoken_confirmation)"
stop_playback

echo "✓ episode-topic e2e passed (legs a, b${AMBIG:+ [$AMBIG]}, c) — cursor=$LATEST topic-target=$TARGET_PID list=$U1 $U2 $U3"
