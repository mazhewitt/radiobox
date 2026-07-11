#!/bin/bash
# Probe v4: full production turn via orchestrator /say after idle, mic recorded.
set -u
TS=$(date +%Y%m%d-%H%M%S)
OUT=/tmp/a10probe/$TS
mkdir -p "$OUT"
echo "v4-say" > "$OUT/type.txt"
amixer -c Array cget numid=5 > "$OUT/amixer.txt" 2>&1
podman exec radiobox-pipewire sh -c "pw-record --target kitchen_mic /tmp/probe-cap.wav" &
REC=$!
sleep 1.0
echo "say_start $(date +%s.%N)" >> "$OUT/markers.txt"
curl -s --max-time 60 -XPOST -H "Content-Type: application/json" -d "{\"text\":\"what is the weather like tomorrow\"}" http://127.0.0.1:8080/say -o "$OUT/say-response.json" -w "say HTTP %{http_code}\n" >> "$OUT/markers.txt"
echo "say_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 1.5
echo "pwplayB_start $(date +%s.%N)" >> "$OUT/markers.txt"
podman exec radiobox-pipewire pw-play --target kitchen /tmp/speech.wav
echo "pwplayB_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 0.5
kill $REC 2>/dev/null
sleep 0.5
podman exec radiobox-pipewire sh -c "pkill -f pw-record" 2>/dev/null
sleep 0.3
podman cp radiobox-pipewire:/tmp/probe-cap.wav "$OUT/cap.wav"
echo "done $TS" >> "$OUT/markers.txt"
