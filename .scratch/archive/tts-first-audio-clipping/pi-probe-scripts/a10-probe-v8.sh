#!/bin/bash
# Probe v8: silently record monitor+mic, wait for a REAL wake turn, auto-stop 25s after.
set -u
TS=$(date +%Y%m%d-%H%M%S)
OUT=/tmp/a10probe/$TS
mkdir -p "$OUT"
echo "v8-real-wake" > "$OUT/type.txt"
amixer -c Array cget numid=5 > "$OUT/amixer.txt" 2>&1
podman exec radiobox-pipewire sh -c "pw-record --target kitchen -P stream.capture.sink=true /tmp/mon.wav" &
podman exec radiobox-pipewire sh -c "pw-record --target kitchen_mic /tmp/mic.wav" &
echo "recorders_started $(date +%s.%N)" >> "$OUT/markers.txt"
timeout 7200 journalctl -f -u radiobox-wakeword -n 0 | grep -m1 "wake detected" >> "$OUT/markers.txt"
echo "wake_seen $(date +%s.%N)" >> "$OUT/markers.txt"
sleep 25
podman exec radiobox-pipewire sh -c "pkill -f pw-record"
sleep 0.5
podman cp radiobox-pipewire:/tmp/mon.wav "$OUT/mon.wav"
podman cp radiobox-pipewire:/tmp/mic.wav "$OUT/mic.wav"
echo "done $(date +%s.%N)" >> "$OUT/markers.txt"
