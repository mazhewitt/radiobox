#!/usr/bin/env bash
# Gate 1.1 (part b): bring up a statically-addressed module-raop-sink targeting
# the Onkyo, with the clock pinned (48000, allowed 44100/48000, fixed quantum).
# No mDNS/Avahi — the sink is configured by IP, mirroring the container design.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs

ONKYO_IP="${ONKYO_IP:-192.168.2.183}"
ONKYO_PORT="${ONKYO_PORT:-7000}"

echo "== pinning the graph clock =="
CLOCK_DIR="$HOME/.config/pipewire/pipewire.conf.d"
mkdir -p "$CLOCK_DIR"
cat > "$CLOCK_DIR/10-clock.conf" <<'EOF'
# Feasibility probe: pin the graph rate so the 44.1k RAOP sink and 48k devices
# coexist without dynamic rate flapping / double-resample.
context.properties = {
    default.clock.rate          = 48000
    default.clock.allowed-rates = [ 44100 48000 ]
    default.clock.quantum       = 512
    default.clock.min-quantum   = 512
    default.clock.max-quantum   = 512
}
EOF

echo "== writing the static RAOP sink module config =="
# raop.transport=udp + raop.encryption.type=RSA is the classic AirTunes/RAOP path
# the Onkyo advertised (ANNOUNCE/SETUP/RECORD). If the receiver refuses this,
# that is the 1.7 "switch to owntone" signal.
cat > "$CLOCK_DIR/20-raop-onkyo.conf" <<EOF
context.modules = [
  { name = libpipewire-module-raop-sink
    args = {
      raop.ip       = "${ONKYO_IP}"
      raop.port     = ${ONKYO_PORT}
      raop.name     = "Onkyo (living_room)"
      raop.transport = "udp"
      raop.encryption.type = "RSA"
      raop.audio.codec     = "PCM"
      stream.props = {
        node.name        = "raop.living_room"
        node.description = "living_room (Onkyo AirPlay)"
        audio.format     = "S16LE"
        audio.rate       = 44100
        audio.channels   = 2
      }
    }
  }
]
EOF

echo "== restarting PipeWire to load the sink =="
systemctl --user restart pipewire wireplumber 2>/dev/null || {
  echo "headless? load it live instead:"
  pw-cli load-module libpipewire-module-raop-sink \
    "{ raop.ip=\"${ONKYO_IP}\" raop.port=${ONKYO_PORT} raop.transport=udp raop.encryption.type=RSA raop.audio.codec=PCM }" \
    || true
}
sleep 3

echo "== current graph =="
wpctl status | tee logs/wpctl-with-raop.txt
if wpctl status | grep -qi 'raop\|living_room\|Onkyo'; then
  echo "PASS: a RAOP sink node is present in the graph."
  echo "      (Presence != working handshake — run 03 to confirm audio.)"
else
  echo "FAIL: no RAOP sink node appeared. Check logs/wpctl-with-raop.txt and"
  echo "      'journalctl --user -u pipewire -n 200' for the module load error."
  exit 1
fi
