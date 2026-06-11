#!/usr/bin/env bash
# Gate 1.5 (load-bearing): wakeword-over-music through the PipeWire CAPTURE path.
#
# Plays music on the kitchen sink (so the XVF hardware AEC has its USB-in
# reference, now supplied by PipeWire), records the XVF PipeWire SOURCE while you
# say "hey jarvis" N times over the music, then scores that capture with the REAL
# baked model from the wakeword image. The model is unchanged vs production — only
# the capture transport changed (PipeWire source vs raw ALSA), which is the whole
# risk this gate retires. A regression here is a HALT per task 1.7.
#
# PRECONDITION: pi-00-setup.sh has run and PipeWire owns the XVF (producers
# stopped). Find the sink/source ids from `wpctl status` if the defaults differ.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs

XVF_CARD="${XVF_CARD:-Array}"
IMAGE="${WAKE_IMAGE:-localhost/radiobox-wakeword:v1.0.0-05c0f1f}"
SAY_COUNT="${SAY_COUNT:-10}"
CONF="${CONF:-0.5}"

SINK_ID="$(wpctl status | awk '/Sinks:/,/Sources:/'   | grep -iE "$XVF_CARD" | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
SRC_ID="$(wpctl status  | awk '/Sources:/,/Filters:/' | grep -iE "$XVF_CARD" | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
[ -z "${SINK_ID:-}" ] && { echo "FAIL: XVF sink not found (run pi-00-setup.sh)"; exit 1; }
[ -z "${SRC_ID:-}" ]  && { echo "FAIL: XVF capture source not found"; exit 1; }
echo "kitchen sink=$SINK_ID  XVF source=$SRC_ID  image=$IMAGE"

echo
echo ">>> Press Enter to START: music will play on the kitchen sink and recording begins."
read -r _
# Pink noise is a deliberately hard AEC stressor; swap for a real track if you have one.
sox -n -t wav - synth 60 pinknoise vol 0.25 2>/dev/null | pw-play --target "$SINK_ID" - &
MUSIC_PID=$!
trap 'kill $MUSIC_PID $REC_PID 2>/dev/null || true' EXIT
sleep 1
pw-record --target "$SRC_ID" --rate 16000 --channels 1 --format s16 logs/wake-cap.wav &
REC_PID=$!

echo
echo ">>> Now say \"hey jarvis\" ${SAY_COUNT} times over the music, ~3 s apart, normal voice."
echo ">>> Press Enter when you've finished all ${SAY_COUNT}."
read -r _
kill "$REC_PID" 2>/dev/null || true; sleep 1
kill "$MUSIC_PID" 2>/dev/null || true
echo "captured: $(du -h logs/wake-cap.wav | cut -f1) → logs/wake-cap.wav"

echo "== scoring with the real baked model (openwakeword in the wakeword image) =="
# The wakeword image lives in ROOTFUL podman storage (the Quadlet runs rootful),
# so score with sudo podman. You may get a sudo prompt.
RESULT="$(sudo podman run --rm --entrypoint python3 \
  -v "$PWD/score_wakeword.py:/score.py:ro" \
  -v "$PWD/logs/wake-cap.wav:/cap.wav:ro" \
  "$IMAGE" /score.py /cap.wav "$CONF" 2>&1)" || { echo "scoring failed:"; echo "$RESULT"; exit 1; }
echo "$RESULT" | tee logs/wake-score.txt
HITS="$(echo "$RESULT" | grep -oE 'detections=[0-9]+' | grep -oE '[0-9]+' | head -1)"

echo
echo "Detected ${HITS:-?}/${SAY_COUNT} over the music."
echo ">>> Does ${HITS:-?}/${SAY_COUNT} meet or beat today's raw-ALSA bar? (y/n)"
echo "    (If marginal, re-run with a real music track, or capture a raw-ALSA baseline"
echo "     for comparison: arecord -D plughw:CARD=${XVF_CARD} -f S16_LE -r16000 -c1 base.wav)"
read -r ok
if [ "$ok" = "y" ]; then
  echo "PASS (1.5): wakeword detection over music preserved via the PipeWire capture node."
else
  echo "FAIL (1.5): detection regressed. HALT — do not commit the migration."
  echo "  Investigate: capture-node channel mapping (XVF AEC output channel), the"
  echo "  source format/resample, and whether hardware_aec stereo selection differs."
  exit 1
fi
