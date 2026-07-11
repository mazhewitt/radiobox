#!/bin/bash
# A10/TTS wake-clipping probe v3: real piper /speak cold vs warm, plus pw-play controls.
set -u
podman cp /home/mazhewitt/tone.wav radiobox-pipewire:/tmp/tone.wav
podman cp /home/mazhewitt/speech.wav radiobox-pipewire:/tmp/speech.wav
TS=$(date +%Y%m%d-%H%M%S)
OUT=/tmp/a10probe/$TS
mkdir -p "$OUT"
amixer -c Array cget numid=5 > "$OUT/amixer.txt" 2>&1
podman exec radiobox-pipewire sh -c "pw-record --target kitchen_mic /tmp/probe-cap.wav" &
REC=$!
sleep 1.0
echo "piperCold_start $(date +%s.%N)" >> "$OUT/markers.txt"
curl -s --max-time 20 -XPOST -H "Content-Type: application/json" -d "{\"text\":\"The weather tomorrow in Kusnacht is sunny with a high of 24 degrees\"}" http://127.0.0.1:8091/speak -o /dev/null -w "piperCold HTTP %{http_code}\n" >> "$OUT/markers.txt"
echo "piperCold_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 1.5
echo "pwplayB_start $(date +%s.%N)" >> "$OUT/markers.txt"
podman exec radiobox-pipewire pw-play --target kitchen /tmp/speech.wav
echo "pwplayB_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 1.5
echo "piperWarm_start $(date +%s.%N)" >> "$OUT/markers.txt"
curl -s --max-time 20 -XPOST -H "Content-Type: application/json" -d "{\"text\":\"The weather tomorrow in Kusnacht is sunny with a high of 24 degrees\"}" http://127.0.0.1:8091/speak -o /dev/null -w "piperWarm HTTP %{http_code}\n" >> "$OUT/markers.txt"
echo "piperWarm_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 1.5
echo "toneD_start $(date +%s.%N)" >> "$OUT/markers.txt"
podman exec radiobox-pipewire pw-play --target kitchen /tmp/tone.wav
echo "toneD_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 0.5
kill $REC 2>/dev/null
sleep 0.5
podman exec radiobox-pipewire sh -c "pkill -f pw-record" 2>/dev/null
sleep 0.3
podman cp radiobox-pipewire:/tmp/probe-cap.wav "$OUT/cap.wav"
echo "done $TS" >> "$OUT/markers.txt"
