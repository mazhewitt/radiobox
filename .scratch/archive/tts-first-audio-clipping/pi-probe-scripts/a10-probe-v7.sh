#!/bin/bash
# Probe v7: real /listen voice turn after idle; sink MONITOR + room mic + mixer all recorded.
set -u
podman cp /home/mazhewitt/speech.wav radiobox-pipewire:/tmp/speech.wav
TS=$(date +%Y%m%d-%H%M%S)
OUT=/tmp/a10probe/$TS
mkdir -p "$OUT"
echo "v7-listen-monitor" > "$OUT/type.txt"
amixer -c Array cget numid=5 > "$OUT/amixer.txt" 2>&1
( while true; do
    V=$(amixer -c Array cget numid=5 2>/dev/null | grep ": values" | tr -d " ")
    echo "$(date +%s.%N) $V"
    sleep 0.05
  done ) > "$OUT/mixer-trace.log" &
MIXPID=$!
podman exec radiobox-pipewire sh -c "pw-record --target kitchen -P stream.capture.sink=true /tmp/mon.wav" &
MON=$!
podman exec radiobox-pipewire sh -c "pw-record --target kitchen_mic /tmp/mic.wav" &
MIC=$!
sleep 1.0
echo "listen_start $(date +%s.%N)" >> "$OUT/markers.txt"
curl -s --max-time 60 -F "file=@/home/mazhewitt/weather-q.wav;type=audio/wav" -F "source=cli" http://127.0.0.1:8080/listen -o "$OUT/listen-response.json" -w "listen HTTP %{http_code}\n" >> "$OUT/markers.txt"
echo "listen_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 8
echo "pwplayB_start $(date +%s.%N)" >> "$OUT/markers.txt"
podman exec radiobox-pipewire pw-play --target kitchen /tmp/speech.wav
echo "pwplayB_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 0.5
kill $MON $MIC $MIXPID 2>/dev/null
sleep 0.5
podman exec radiobox-pipewire sh -c "pkill -f pw-record"
sleep 0.3
podman cp radiobox-pipewire:/tmp/mon.wav "$OUT/mon.wav"
podman cp radiobox-pipewire:/tmp/mic.wav "$OUT/mic.wav"
echo "done $TS" >> "$OUT/markers.txt"
