#!/usr/bin/env bash
# Gate 1.3: prove the AirPlay SET_PARAMETER volume path + the read-back that the
# resolver's living_room /volume/host will rely on. Sets wpctl volume on the RAOP
# node and reads it back; you confirm the Onkyo's own volume moves.
set -euo pipefail
cd "$(dirname "$0")"

SINK_ID="$(wpctl status | awk '/Sinks:/,/Sources:/' | grep -iE 'raop|living_room|onkyo' | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
if [ -z "${SINK_ID:-}" ]; then echo "FAIL: RAOP sink not found; run 02/03 first."; exit 1; fi
echo "RAOP sink id = $SINK_ID"
echo "Start a tone playing in another terminal (./03-raop-play-test.sh) so the change is audible."

for v in 0.30 0.60 0.90; do
  echo "-- set-volume $v --"
  wpctl set-volume "$SINK_ID" "$v"
  sleep 1
  echo -n "   read-back: "; wpctl get-volume "$SINK_ID"
  sleep 2
done

echo
echo ">>> Did the Onkyo's volume audibly change across 30% -> 60% -> 90%? (y/n)"
read -r moved
if [ "$moved" = "y" ]; then
  echo "PASS (1.3): wpctl set-volume drives the Onkyo (SET_PARAMETER), and get-volume reads back."
  echo "            -> resolver living_room volume can convert round(linear*100) <-> percent."
else
  echo "FAIL (1.3): volume did not track. Living_room /volume/host would not work over RAOP."
  echo "  -> Note in OUTCOMES.md; may need owntone (which exposes its own volume node)."
  exit 1
fi
