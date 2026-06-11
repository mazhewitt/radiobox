#!/usr/bin/env bash
# Pi gate setup (replaces the RAOP setup 01/02 for the pivoted design): install
# PipeWire + tooling on the Pi (throwaway probe, NOT the deployment path), pin
# the graph clock, and load the `living_room` **pipe-sink** — a 44.1 kHz S16LE
# stereo sink that writes raw PCM to a FIFO. In the committed design the pyatv
# sidecar reads that FIFO and streams to the Onkyo; for the PipeWire-only gates
# (1.4/1.6) the FIFO just has to exist so we can prove the kitchen↔living_room
# graph behaves (cross-format coexistence + live retarget) without the receiver.
#
# Run this once on the Pi before 05/06/07. The Onkyo is NOT required for setup.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p logs

FIFO="${RADIOBOX_AIRPLAY_FIFO:-/tmp/radiobox-living-room.pcm}"

echo "== installing PipeWire stack (sudo apt) =="
sudo apt-get update
# pipewire-audio carries the pipe-tunnel module on modern Debian; sox gives us a
# tone generator for the gates. No RAOP module needed — the Onkyo is AirPlay-2.
sudo apt-get install -y \
  pipewire pipewire-bin pipewire-pulse pipewire-audio wireplumber \
  libspa-0.2-modules sox 2>/dev/null || \
sudo apt-get install -y pipewire pipewire-bin pipewire-pulse wireplumber sox

echo "== checking the pipe-tunnel module is present =="
if find /usr/lib -name 'libpipewire-module-pipe-tunnel.so' 2>/dev/null | grep -q .; then
  echo "PASS: pipe-tunnel module found:"; find /usr/lib -name 'libpipewire-module-pipe-tunnel.so'
else
  echo "FAIL: libpipewire-module-pipe-tunnel.so not found (need it for the pipe-sink)."
  echo "  Try: apt-cache search pipewire | grep -i pipe ; it usually ships in pipewire-audio."
  exit 1
fi

echo "== pinning the graph clock (48k base, 44.1k allowed, fixed quantum) =="
CONF_DIR="$HOME/.config/pipewire/pipewire.conf.d"
mkdir -p "$CONF_DIR"
cat > "$CONF_DIR/10-clock.conf" <<'EOF'
# Probe: pin the graph rate so the 44.1k pipe-sink and the 48k XVF coexist
# without dynamic rate flapping / double-resample. Mirrors the committed config.
context.properties = {
    default.clock.rate          = 48000
    default.clock.allowed-rates = [ 44100 48000 ]
    default.clock.quantum       = 512
    default.clock.min-quantum   = 512
    default.clock.max-quantum   = 512
}
EOF

echo "== writing the living_room pipe-sink module config =="
# tunnel.mode=sink ⇒ a sink node whose audio is written to pipe.filename (a FIFO).
cat > "$CONF_DIR/20-living-room-pipe.conf" <<EOF
context.modules = [
  { name = libpipewire-module-pipe-tunnel
    args = {
      tunnel.mode   = sink
      pipe.filename = "${FIFO}"
      audio.format  = S16LE
      audio.rate    = 44100
      audio.channels = 2
      stream.props = {
        node.name        = "living_room"
        node.description = "living_room (Onkyo via pyatv FIFO)"
      }
    }
  }
]
EOF

echo "== restarting the user PipeWire stack =="
systemctl --user daemon-reload || true
systemctl --user restart pipewire pipewire-pulse wireplumber 2>/dev/null || {
  echo "headless? run the gates under: dbus-run-session -- bash -c 'pipewire & wireplumber & sleep 2; ...'"
}
sleep 2

echo "== current graph (expect both the XVF 'Array' sink and 'living_room') =="
wpctl status | tee logs/wpctl-pi-setup.txt
if wpctl status | grep -qi 'living_room'; then
  echo "PASS: living_room pipe-sink present; FIFO at ${FIFO}"
else
  echo "FAIL: living_room pipe-sink did not appear — see 'journalctl --user -u pipewire -n 200'."
  exit 1
fi
