#!/bin/bash
# Probe v9: silently record sink-monitor + mic; stop only after a DISPATCHED
# real turn (ghost wakes / no-speech bails keep recording). Stop = dispatch
# log + 15 s (reply and content start land before the dispatch line).
set -u
TS=$(date +%Y%m%d-%H%M%S)
OUT=/tmp/a10probe/$TS
mkdir -p "$OUT"
echo "v9-real-turn-dispatch-stop" > "$OUT/type.txt"
amixer -c Array cget numid=5 > "$OUT/amixer.txt" 2>&1
podman exec radiobox-pipewire sh -c "pw-record --target kitchen -P stream.capture.sink=true /tmp/mon.wav" &
podman exec radiobox-pipewire sh -c "pw-record --target kitchen_mic /tmp/mic.wav" &
echo "recorders_started $(date +%s.%N)" >> "$OUT/markers.txt"
timeout 10800 journalctl -f -u radiobox-wakeword -n 0 | grep -m1 "dispatch to http://127.0.0.1:8080/listen ok" >> "$OUT/markers.txt"
echo "dispatch_seen $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 15
podman exec radiobox-pipewire sh -c "pkill -f pw-record"
sleep 0.5
podman cp radiobox-pipewire:/tmp/mon.wav "$OUT/mon.wav"
podman cp radiobox-pipewire:/tmp/mic.wav "$OUT/mic.wav"
echo "done $(date +%s.%N)" >> "$OUT/markers.txt"
