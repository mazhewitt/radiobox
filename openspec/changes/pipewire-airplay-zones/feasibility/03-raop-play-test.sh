#!/usr/bin/env bash
# Gate 1.2: play a known tone to the RAOP sink and confirm audio comes out of the
# Onkyo. Captures the PipeWire log around the RAOP handshake.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs

echo "== identifying the RAOP sink =="
SINK_ID="$(wpctl status | awk '/Sinks:/,/Sources:/' | grep -iE 'raop|living_room|onkyo' | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
if [ -z "${SINK_ID:-}" ]; then
  echo "FAIL: could not find the RAOP sink id in 'wpctl status'. Run 02 first."
  wpctl status; exit 1
fi
echo "RAOP sink id = $SINK_ID"

echo "== making it the default + capturing logs =="
wpctl set-default "$SINK_ID"
( journalctl --user -u pipewire -f > logs/raop-handshake.log 2>&1 & echo $! > logs/.jpid ) || true

echo "== generating a 10s 440Hz tone to the RAOP sink =="
# Prefer a generated tone so we don't depend on a wav file being present.
if command -v pw-play >/dev/null && command -v sox >/dev/null; then
  sox -n -t wav - synth 10 sine 440 vol 0.3 | pw-play --target "$SINK_ID" -
elif command -v speaker-test >/dev/null; then
  PULSE_SINK="$SINK_ID" timeout 10 speaker-test -t sine -f 440 -l 1 || true
else
  echo "Install sox (apt-get install -y sox) or use paplay on a wav file."
  echo "  paplay --device=<sink-name> /usr/share/sounds/alsa/Front_Center.wav"
fi

[ -f logs/.jpid ] && kill "$(cat logs/.jpid)" 2>/dev/null || true; rm -f logs/.jpid

echo
echo ">>> Did you HEAR the 440 Hz tone from the Onkyo speakers? (y/n)"
read -r heard
if [ "$heard" = "y" ]; then
  echo "PASS (1.2): audio reaches the Onkyo over RAOP. Handshake log: logs/raop-handshake.log"
else
  echo "FAIL (1.2): no audio from the Onkyo."
  echo "  -> This is the 1.7 decision point: inspect logs/raop-handshake.log for an"
  echo "     ANNOUNCE/SETUP/RECORD rejection. If the receiver refuses legacy RAOP,"
  echo "     pivot the sender to an owntone sidecar (design Decision 2 fallback)."
  exit 1
fi
