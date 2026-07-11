#!/bin/bash
# Probe v5: real Channel::Voice turn via /listen after idle; mic + mixer both recorded.
set -u
podman cp /home/mazhewitt/speech.wav radiobox-pipewire:/tmp/speech.wav
TS=$(date +%Y%m%d-%H%M%S)
OUT=/tmp/a10probe/$TS
mkdir -p "$OUT"
echo "v5-listen" > "$OUT/type.txt"
amixer -c Array cget numid=5 > "$OUT/amixer.txt" 2>&1
# 50ms mixer poll: timestamp, PCM values, mute switch
( while true; do
    V=$(amixer -c Array cget numid=5 2>/dev/null | grep ": values" | tr -d " ")
    echo "$(date +%s.%N) $V"
    sleep 0.05
  done ) > "$OUT/mixer-trace.log" &
MIXPID=$!
podman exec radiobox-pipewire sh -c "pw-record --target kitchen_mic /tmp/probe-cap.wav" &
REC=$!
sleep 1.0
echo "listen_start $(date +%s.%N)" >> "$OUT/markers.txt"
curl -s --max-time 60 -F "file=@/home/mazhewitt/weather-q.wav;type=audio/wav" -F "source=cli" http://127.0.0.1:8080/listen -o "$OUT/listen-response.json" -w "listen HTTP %{http_code}\n" >> "$OUT/markers.txt"
echo "listen_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 8
echo "pwplayB_start $(date +%s.%N)" >> "$OUT/markers.txt"
podman exec radiobox-pipewire pw-play --target kitchen /tmp/speech.wav
echo "pwplayB_end $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 0.5
kill $REC $MIXPID 2>/dev/null
sleep 0.5
podman exec radiobox-pipewire sh -c "pkill -f pw-record" 2>/dev/null
sleep 0.3
podman cp radiobox-pipewire:/tmp/probe-cap.wav "$OUT/cap.wav"
echo "done $TS" >> "$OUT/markers.txt"
