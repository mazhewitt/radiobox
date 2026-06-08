#!/usr/bin/env bash
# Gate 1.5 (Pi): the load-bearing gate. Capture from the XVF via a PipeWire
# capture node while music plays on the kitchen sink, and confirm wakeword
# detection over music still meets today's bar. The XVF does hardware AEC from
# its USB-in playback signal, which PipeWire now supplies — this verifies the
# changed *capture path* (PipeWire node vs raw ALSA) did not regress detection.
#
# A regression here is a HALT-AND-INVESTIGATE per task 1.7 — it would block the
# whole migration, so treat a fail seriously.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs
XVF_CARD="${XVF_CARD:-Array}"

# PRECONDITION: pi-00-setup.sh has run (PipeWire installed + clock pinned) and
# PipeWire owns the XVF — i.e. the raw-ALSA producers are stopped so the card is
# free for PipeWire's capture node:
#   sudo systemctl stop radiobox-resolver radiobox-librespot radiobox-piper radiobox-wakeword
# Then run a wakeword instance pointed at the PipeWire SOURCE id this prints
# (NOT raw ALSA) — that captured-path swap is exactly what this gate de-risks.

echo "== capture node present? =="
wpctl status | awk '/Sources:/,/Filters:/' | tee logs/wpctl-sources.txt
SRC_ID="$(wpctl status | awk '/Sources:/,/Filters:/' | grep -iE "$XVF_CARD" | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
[ -z "${SRC_ID:-}" ] && { echo "FAIL: no PipeWire capture node on $XVF_CARD"; exit 1; }
echo "capture source id = $SRC_ID"

KITCHEN_ID="$(wpctl status | awk '/Sinks:/,/Sources:/' | grep -iE "$XVF_CARD" | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
echo "== start music on the kitchen sink (id=$KITCHEN_ID) =="
sox -n -t wav - synth 120 sine 220 sine 440 vol 0.3 2>/dev/null | pw-play --target "$KITCHEN_ID" - &
MUSIC_PID=$!
trap 'kill $MUSIC_PID 2>/dev/null || true' EXIT

echo "== record 20s from the capture node while music plays =="
timeout 20 pw-record --target "$SRC_ID" logs/aec-capture.wav || true
echo "Saved logs/aec-capture.wav — the music should be largely cancelled (AEC) vs your voice."

echo
echo ">>> Now run the REAL wakeword container/pipeline against this capture node"
echo "    (point it at PipeWire source id $SRC_ID) and say the wake word 10x over"
echo "    the music. How many were detected?"
read -r hits
echo ">>> What is today's baseline (raw-ALSA) detection rate over comparable music? (x/10)"
read -r baseline
echo "detections over music: ${hits}/10 (baseline ${baseline}/10)" | tee logs/wakeword-result.txt
echo
echo ">>> Does ${hits}/10 meet or beat today's bar? (y/n)"
read -r ok
if [ "$ok" = "y" ]; then
  echo "PASS (1.5): wakeword detection over music preserved via the PipeWire capture node."
else
  echo "FAIL (1.5): detection regressed. HALT — do not commit the migration."
  echo "  Investigate: capture-node format vs raw ALSA, channel mapping, AEC ref level."
  exit 1
fi
