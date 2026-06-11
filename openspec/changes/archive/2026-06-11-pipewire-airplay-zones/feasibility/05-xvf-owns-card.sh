#!/usr/bin/env bash
# Gate 1.4 (Pi): let PipeWire own hw:CARD=Array (XVF) exclusively as the kitchen
# sink; play sustained content >=10 min; watch for xruns; confirm the graph rate
# stays 48 kHz even with the 44.1 kHz living_room pipe-sink present (no
# double-resample flap). Run pi-00-setup.sh first.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs
XVF_CARD="${XVF_CARD:-Array}"

echo "== confirm nothing else holds the XVF =="
echo "  Stop the Radiobox audio producers first so dmix releases the card (the"
echo "  audio-tee is already inactive on direct-48k; resolver/librespot/piper/"
echo "  wakeword hold the XVF via dmix):"
echo "    sudo systemctl stop radiobox-resolver radiobox-librespot radiobox-piper radiobox-wakeword 2>/dev/null || true"
aplay -l | grep -i "$XVF_CARD" || { echo "FAIL: card '$XVF_CARD' not in aplay -l"; exit 1; }

echo "== confirm PipeWire opened the XVF as a sink =="
wpctl status | tee logs/wpctl-pi.txt
KITCHEN_ID="$(wpctl status | awk '/Sinks:/,/Sources:/' | grep -iE "alsa.*$XVF_CARD|$XVF_CARD" | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
[ -z "${KITCHEN_ID:-}" ] && { echo "FAIL: no PipeWire sink on $XVF_CARD"; exit 1; }
echo "kitchen sink id = $KITCHEN_ID"

echo "== 10-min sustained play with xrun watch =="
( journalctl --user -u pipewire -f | grep -i --line-buffered 'xrun\|suspend\|rate' > logs/xrun-watch.log 2>&1 & echo $! > logs/.xpid ) || true
echo "Playing 10 min of pink noise to the kitchen sink. Listen for dropouts/glitches."
sox -n -t wav - synth 600 pinknoise vol 0.2 2>/dev/null | pw-play --target "$KITCHEN_ID" - || \
  speaker-test -D "hw:CARD=$XVF_CARD" -t pink -l 1 || true
[ -f logs/.xpid ] && kill "$(cat logs/.xpid)" 2>/dev/null || true; rm -f logs/.xpid

echo "== graph rate check (should read 48000) =="
pw-metadata -n settings 0 clock.rate 2>/dev/null | tee logs/clock-rate.txt || wpctl status | grep -i rate || true

echo
echo ">>> Any audible dropouts/glitches over the 10 min? (y=glitches/n=clean)"
read -r glitch
echo ">>> Did clock.rate stay 48000 with the 44.1k living_room pipe-sink also loaded? (y/n)"
read -r rate48
if [ "$glitch" = "n" ] && [ "$rate48" = "y" ]; then
  echo "PASS (1.4): PipeWire owns the XVF cleanly at a pinned 48 kHz. xrun log: logs/xrun-watch.log"
else
  echo "FAIL (1.4): instability or rate flap. Tune quantum/rtprio before committing the topology."
  exit 1
fi
