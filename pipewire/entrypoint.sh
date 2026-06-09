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

# Dev-host kitchen sink: on a host with no XVF3800 (UTM), the WirePlumber rename
# rule has nothing to match, so there is no `kitchen` sink and content has
# nowhere local to play. When RADIOBOX_KITCHEN_ALSA_PATH is set (UTM host_vars),
# create an explicit ALSA sink named `kitchen` on that PCM — for UTM that's the
# emulated card the VM forwards to the Mac's speakers. Unset on the Pi, where the
# XVF rename path supplies `kitchen`, so this drop-in never exists there.
if [ -n "${RADIOBOX_KITCHEN_ALSA_PATH:-}" ]; then
  cat > /etc/pipewire/pipewire.conf.d/20-kitchen-alsa.conf <<EOF
context.objects = [
  {
    factory = adapter
    args = {
      factory.name     = api.alsa.pcm.sink
      node.name        = "kitchen"
      node.nick        = "kitchen"
      node.description = "kitchen (local ALSA ${RADIOBOX_KITCHEN_ALSA_PATH})"
      media.class      = "Audio/Sink"
      api.alsa.path    = "${RADIOBOX_KITCHEN_ALSA_PATH}"
      audio.channels   = 2
      audio.rate       = 48000
      audio.position   = [ FL FR ]
      # VM-friendly buffering: the global graph quantum is pinned at 512 for the
      # Pi's XVF/living_room coexistence, but UTM's emulated HDA card underruns
      # at that size under VM scheduling jitter (→ crackle/distortion). Use
      # IRQ/period-based scheduling instead of PipeWire's timer (robust against a
      # jittery virtual clock) and give the hardware ring a deep buffer + headroom.
      api.alsa.disable-tsched = true
      api.alsa.period-size    = 1024
      api.alsa.periods        = 4
      api.alsa.headroom       = 8192
    }
  }
]
EOF
  echo "radiobox-pipewire: kitchen ALSA sink → ${RADIOBOX_KITCHEN_ALSA_PATH}"
fi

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
