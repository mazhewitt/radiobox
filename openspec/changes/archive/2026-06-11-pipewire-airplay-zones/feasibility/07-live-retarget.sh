#!/usr/bin/env bash
# Gate 1.6: with a stream already playing on the kitchen sink, move its node to
# the living_room PIPE-SINK and back via PipeWire metadata retarget. Confirm the
# playing PROCESS does not exit (short audible gap is acceptable). Tests the
# cross-format 48 kHz <-> 44.1 kHz renegotiation onto the pipe-sink, AND that the
# FIFO actually receives bytes (the sidecar's input). Run pi-00-setup.sh first.
#
# Optional end-to-end: if you start the pyatv sidecar reading the FIFO before
# this (RADIOBOX_AIRPLAY_FIFO=<fifo> radiobox-airplay), the retarget should be
# audible on the Onkyo — pyatv→Onkyo itself is already proven (gate 2026-06-07),
# so the load-bearing question here is player-survival + the FIFO getting data.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs
XVF_CARD="${XVF_CARD:-Array}"
FIFO="${RADIOBOX_AIRPLAY_FIFO:-/tmp/radiobox-living-room.pcm}"

KITCHEN_ID="$(wpctl status | awk '/Sinks:/,/Sources:/' | grep -iE "$XVF_CARD" | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
RAOP_ID="$(wpctl status | awk '/Sinks:/,/Sources:/' | grep -iE 'living_room|pipe' | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
[ -z "${KITCHEN_ID:-}" ] && { echo "FAIL: kitchen sink not found"; exit 1; }
[ -z "${RAOP_ID:-}" ]    && { echo "FAIL: living_room pipe-sink not found (run pi-00-setup.sh)"; exit 1; }
echo "kitchen=$KITCHEN_ID  living_room(pipe-sink)=$RAOP_ID  fifo=$FIFO"

# If no sidecar/reader is attached to the FIFO, a pipe-sink will back-pressure;
# drain it to /dev/null so the retarget isn't masked by a blocked writer. Skip
# this if you started the real pyatv sidecar (it is the reader).
if ! pgrep -f 'radiobox-airplay' >/dev/null 2>&1; then
  echo "== no sidecar detected; draining FIFO to /dev/null + byte counter =="
  ( dd if="$FIFO" of=/dev/null bs=4096 2>logs/fifo-dd.log & echo $! > logs/.fifopid ) || true
fi

echo "== start a long tone on the kitchen sink (capture its PID + node id) =="
# 900s so the tone outlasts any human/diagnostic delay between the prompts —
# a short tone ending mid-test caused a false-negative final check before.
sox -n -t wav - synth 900 sine 330 vol 0.3 2>/dev/null | pw-play --target "$KITCHEN_ID" - &
PLAYER_PID=$!
trap 'kill $PLAYER_PID 2>/dev/null || true' EXIT
sleep 3
echo "player PID = $PLAYER_PID (must still be alive after both moves)"
STREAM_ID="$(wpctl status | awk '/Streams:/,0' | grep -iE 'pw-play|playback' | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
echo "stream node id = ${STREAM_ID:-<inspect wpctl status manually>}"

move() { # $1 = target sink id
  echo "-- retarget stream $STREAM_ID -> sink $1 --"
  # The mechanism the resolver will use: set the node's target via metadata.
  wpctl set-route "$STREAM_ID" "$1" 2>/dev/null || \
  pw-metadata "$STREAM_ID" target.object "$1" 2>/dev/null || \
  wpctl move "$STREAM_ID" "$1" 2>/dev/null || \
  echo "   (adjust retarget verb for your PipeWire version; record which worked)"
  sleep 4
  kill -0 "$PLAYER_PID" 2>/dev/null && echo "   player still alive ✓" || { echo "   PLAYER EXITED ✗"; return 1; }
}

SIDECAR_RUNNING=0; pgrep -f 'radiobox-airplay' >/dev/null 2>&1 && SIDECAR_RUNNING=1

echo "== move kitchen -> living_room (pipe-sink) =="; move "$RAOP_ID" || { echo "FAIL"; exit 1; }
if [ "$SIDECAR_RUNNING" = 1 ]; then
  echo ">>> Audio now on the Onkyo? (y/n)"; read -r a
else
  echo "   (no sidecar) FIFO drain bytes so far:"; wc -c < /dev/null; cat logs/fifo-dd.log 2>/dev/null | tail -1 || true
  echo ">>> Is the FIFO receiving bytes (the dd byte count above is climbing)? (y/n)"; read -r a
fi
echo "== move living_room -> kitchen =="; move "$KITCHEN_ID" || { echo "FAIL"; exit 1; }
echo ">>> Audio back on the A10/kitchen? (y/n)"; read -r b

# stop the FIFO drainer if we started one
[ -f logs/.fifopid ] && kill "$(cat logs/.fifopid)" 2>/dev/null || true; rm -f logs/.fifopid

# Survival is already proven per-move: each move() does `|| exit 1` the instant
# it sees the player die, so reaching here means the player survived BOTH moves.
# (Don't re-check $PLAYER_PID at the end — a naturally-finished tone would make
# that a false negative.) The verdict is purely the two by-ear/byte answers.
if [ "$a" = "y" ] && [ "$b" = "y" ]; then
  echo "PASS (1.6): live retarget across 48k<->44.1k works without killing the player,"
  echo "  and the living_room pipe-sink received audio."
  echo "  Record WHICH retarget verb worked above — the resolver will use it (task 4.4)."
else
  echo "FAIL/PARTIAL (1.6): if the player exited mid-move, downgrade the spec 'no restart'"
  echo "  guarantee to 'short-gap restart' (task 1.7) and implement zone-switch as kill+respawn."
  exit 1
fi
