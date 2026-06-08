#!/usr/bin/env bash
# radiobox-pipewire entrypoint (pipewire-airplay-zones §2.1/§2.3).
#
# Runs PipeWire + pipewire-pulse + WirePlumber headless in a container, with the
# PipeWire/Pulse sockets on a shared volume so producer containers can connect.
# Config templates are envsubst'd from the rendered env (FIFO path, XVF card,
# PCM level) into the standard drop-in dirs before the daemons start.
set -euo pipefail

# dbus-run-session requires a PRIVATE XDG_RUNTIME_DIR (0700) — it refuses a
# world-writable one. This is separate from the shared PipeWire socket dir.
export XDG_RUNTIME_DIR=/tmp/xdg-runtime
mkdir -p "$XDG_RUNTIME_DIR"
chmod 0700 "$XDG_RUNTIME_DIR"

# The PipeWire + Pulse sockets live on a shared volume (producers mount the same
# volume and point PIPEWIRE_RUNTIME_DIR / PULSE_SERVER at it). PipeWire honours
# PIPEWIRE_RUNTIME_DIR for its socket independently of XDG_RUNTIME_DIR, so this
# dir CAN be world-accessible (it's not the dbus one). 0777 lets producer
# containers running as other UIDs reach the sockets (single trusted host).
export PIPEWIRE_RUNTIME_DIR="${RADIOBOX_PIPEWIRE_RUNTIME_DIR:-/run/pipewire}"
export PULSE_RUNTIME_PATH="$PIPEWIRE_RUNTIME_DIR/pulse"
mkdir -p "$PIPEWIRE_RUNTIME_DIR" "$PULSE_RUNTIME_PATH"
chmod 0777 "$PIPEWIRE_RUNTIME_DIR" "$PULSE_RUNTIME_PATH"

# FIFO for the living_room pipe-sink, on the shared volume the airplay sidecar
# mounts. pipe-tunnel creates it; pre-creating the dir keeps perms sane.
export RADIOBOX_AIRPLAY_FIFO="${RADIOBOX_AIRPLAY_FIFO:-/run/radiobox-airplay/living-room.pcm}"
mkdir -p "$(dirname "$RADIOBOX_AIRPLAY_FIFO")"
chmod 0777 "$(dirname "$RADIOBOX_AIRPLAY_FIFO")"

# Render config drop-ins into the STANDARD .conf.d merge dirs. PipeWire loads its
# base /usr/share/pipewire/pipewire.conf then merges every */pipewire.conf.d/*;
# overriding PIPEWIRE_CONFIG_DIR would replace (not extend) that search path and
# lose the base config — so we drop into /etc/...conf.d/ and leave the env alone.
CONF_SRC=/opt/radiobox/pipewire-config
mkdir -p /etc/pipewire/pipewire.conf.d /etc/wireplumber/wireplumber.conf.d
for f in "$CONF_SRC"/pipewire/pipewire.conf.d/*; do
  envsubst < "$f" > "/etc/pipewire/pipewire.conf.d/$(basename "$f")"
done
for f in "$CONF_SRC"/wireplumber/wireplumber.conf.d/*; do
  envsubst < "$f" > "/etc/wireplumber/wireplumber.conf.d/$(basename "$f")"
done

# Set the XVF DAC output level once the card is open (gate 1.4 finding: PipeWire
# resets the XVF `PCM` mixer to a quiet default → the A10 sleeps on the weak aux
# signal). RADIOBOX_XVF_CARD / RADIOBOX_XVF_PCM_LEVEL come from the env.
set_xvf_pcm_level() {
  local card="${RADIOBOX_XVF_CARD:-Array}" level="${RADIOBOX_XVF_PCM_LEVEL:-100}"
  for _ in $(seq 1 20); do
    if amixer -c "$card" sget PCM >/dev/null 2>&1; then
      amixer -c "$card" sset PCM "${level}%" unmute >/dev/null 2>&1 || true
      echo "radiobox-pipewire: set XVF($card) PCM to ${level}%"
      return 0
    fi
    sleep 1
  done
  echo "radiobox-pipewire: note — XVF card '$card' PCM control not found (no XVF on this host?)" >&2
}

# Make `kitchen` (the renamed XVF sink) the default sink so unrouted content and
# voice feedback land there rather than on a HDMI fallback.
set_default_kitchen() {
  for _ in $(seq 1 20); do
    local id
    id="$(wpctl status 2>/dev/null | awk '/Sinks:/,/Sources:/' | grep -i 'kitchen' \
          | grep -oE '[0-9]+\.' | head -1 | tr -d '.')"
    if [ -n "${id:-}" ]; then
      wpctl set-default "$id" >/dev/null 2>&1 || true
      echo "radiobox-pipewire: default sink = kitchen (id $id)"
      return 0
    fi
    sleep 1
  done
  echo "radiobox-pipewire: note — kitchen sink not found to set as default (no XVF on this host?)" >&2
}
( sleep 5; set_xvf_pcm_level; set_default_kitchen ) &

# WirePlumber needs a session bus; run the whole stack under one. `wait -n` exits
# if any daemon dies so systemd restarts the unit (Restart=on-failure) rather
# than running degraded.
exec dbus-run-session -- bash -c '
  pipewire &
  pipewire-pulse &
  wireplumber &
  wait -n
'
