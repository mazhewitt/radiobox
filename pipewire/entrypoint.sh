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
      # Keep the ALSA device OPEN and processing even with no connected client.
      # PipeWire closes/suspends a clientless sink's device (independent of the
      # WirePlumber suspend hook, which we also disable), so each short cue's
      # pw-play opens→plays→closes and the device-open latency swallows the start
      # of a ~0.4 s boop/ack. node.always-process keeps the node driving the
      # device, so cues mix straight into the live output — the native equivalent
      # of a keep-alive, with no extra stream. Also keeps the A10 amp awake
      # (gate-1.4). The large headroom absorbs the VM clock jitter (avoids the
      # underrun crackle that originally motivated disable-tsched).
      node.always-process = true
      api.alsa.headroom = 8192
    }
  }
]
EOF
  echo "radiobox-pipewire: kitchen ALSA sink → ${RADIOBOX_KITCHEN_ALSA_PATH}"
fi

# Dev-host kitchen_mic source: mirror the Pi's capture path on a host with no
# XVF3800 (Fusion VM). On the Pi, PipeWire owns the XVF card and WirePlumber
# renames its input to the `kitchen_mic` source that the `kitchen_capture` ALSA
# PCM (satellite/etc/asound.conf) binds to — that is how the wakeword captures
# THROUGH the engine. On the dev VM, WirePlumber's ALSA monitor enumerates no
# cards in-container, so there is no auto-created source. When
# RADIOBOX_KITCHEN_MIC_ALSA_PATH is set (Fusion host_vars), create an explicit
# ALSA capture source named `kitchen_mic` on that PCM — symmetric with the
# `kitchen` sink above — so `wake_capture_device: kitchen_capture` works exactly
# as on the Pi. Unset on the Pi, where the XVF rename supplies `kitchen_mic`.
# NB: a Fusion HD-Audio capture device with no host-mic passthrough opens cleanly
# but yields digital silence; the topology still mirrors the Pi and goes live the
# moment Fusion is granted the Mac microphone.
if [ -n "${RADIOBOX_KITCHEN_MIC_ALSA_PATH:-}" ]; then
  cat > /etc/pipewire/pipewire.conf.d/21-kitchen-mic-alsa.conf <<EOF
context.objects = [
  {
    factory = adapter
    args = {
      factory.name     = api.alsa.pcm.source
      node.name        = "kitchen_mic"
      node.nick        = "kitchen_mic"
      node.description = "kitchen_mic (local ALSA ${RADIOBOX_KITCHEN_MIC_ALSA_PATH})"
      media.class      = "Audio/Source"
      api.alsa.path    = "${RADIOBOX_KITCHEN_MIC_ALSA_PATH}"
      audio.channels   = 2
      audio.rate       = 48000
      audio.position   = [ FL FR ]
      # Keep the capture device open and processing even with no connected
      # client, so the wakeword's kitchen_capture stream gets frames immediately
      # rather than eating a device-open resume at the start of each turn.
      node.always-process = true
      api.alsa.headroom = 8192
    }
  }
]
EOF
  echo "radiobox-pipewire: kitchen_mic ALSA source → ${RADIOBOX_KITCHEN_MIC_ALSA_PATH}"
fi

# Set the XVF DAC output level once the card is open (gate 1.4 finding: PipeWire
# resets the XVF `PCM` mixer to a quiet default → the A10 sleeps on the weak aux
# signal). RADIOBOX_XVF_CARD / RADIOBOX_XVF_PCM_LEVEL come from the env.
# RADIOBOX_XVF_PCM_LEVEL must agree with xvf3800_init_pcm_baseline (§D9 unified
# volume knob) — on XVF hosts it is derived from that var in host_vars, and
# verify.sh Probe XVF3 asserts the two writers match. A hardcoded 100% here
# clobbered the baseline on every engine restart (2026-07-12 replug validation).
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

# Open the native PipeWire sockets to non-root producers (§3.3 producer cutover).
# The daemon creates pipewire-0 / pipewire-0-manager owned by root, mode 0755 —
# others have no WRITE bit, and connect(2) on a Unix socket needs write, so a
# non-root producer (piper uid 1000, wakeword uid 10001) gets
# `pw_context_connect() failed: Permission denied` from pw-play / mpv --ao=pipewire
# (the resolver only worked because it runs as root). chmod 0777 once the daemon
# has created them, mirroring the 0777 on the runtime dir + the pulse socket. This
# is the single-trusted-host model — every producer is ours. Without it, all
# non-root voice feedback (boop, canned acks, Piper TTS) is silently dropped.
relax_socket_perms() {
  for _ in $(seq 1 40); do
    if [ -S "$PIPEWIRE_RUNTIME_DIR/pipewire-0" ]; then
      chmod 0777 "$PIPEWIRE_RUNTIME_DIR"/pipewire-0 \
                 "$PIPEWIRE_RUNTIME_DIR"/pipewire-0-manager 2>/dev/null || true
      echo "radiobox-pipewire: relaxed native socket perms to 0777 (non-root producers)"
      return 0
    fi
    sleep 0.5
  done
  echo "radiobox-pipewire: WARNING — native socket never appeared; non-root producers will fail to connect" >&2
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
# Dev-host capture enable: the Fusion HD-Audio card boots with its analog
# `Capture` switch muted at 0 dB and `Mic Boost` at zero, so `kitchen_mic` (and
# thus the wakeword) gets digital silence even with the host mic passed through.
# When RADIOBOX_KITCHEN_MIC_ALSA_PATH is set (dev VM only — the Pi's XVF has no
# such controls), unmute and open the capture path so the host mic is audible to
# the wake loop. Mirrors set_xvf_pcm_level for the capture side. No-op/best-effort
# on any card whose control set differs (|| true).
set_kitchen_mic_capture_level() {
  local path="${RADIOBOX_KITCHEN_MIC_ALSA_PATH:-}"
  [ -n "$path" ] || return 0
  # "hw:0,0" → card index "0".
  local card="${path#hw:}"; card="${card%%,*}"
  case "$card" in ''|*[!0-9]*) card=0 ;; esac
  for _ in $(seq 1 20); do
    if amixer -c "$card" sget Capture >/dev/null 2>&1; then
      amixer -c "$card" sset Capture 100% cap unmute >/dev/null 2>&1 || true
      amixer -c "$card" sset 'Mic Boost' 100% >/dev/null 2>&1 || true
      echo "radiobox-pipewire: enabled capture on card $card (Capture unmuted @100%, Mic Boost max)"
      return 0
    fi
    sleep 1
  done
  echo "radiobox-pipewire: note — capture 'Capture' control not found on card '$card' (no local mic?)" >&2
}
# Dev-host playback enable: the Fusion HD-Audio card boots with its `Master`
# playback control muted at -64 dB, so the `kitchen` sink (api.alsa.pcm.sink on
# this card) produces digital silence even though PipeWire routes to it. When
# RADIOBOX_KITCHEN_ALSA_PATH is set (dev VM only — the Pi's XVF has no `Master`,
# its DAC level is handled by set_xvf_pcm_level), unmute and open the playback
# path so audio reaches the Mac speakers. Mirrors set_kitchen_mic_capture_level
# for the output side. Best-effort on any control the card lacks (|| true).
set_kitchen_playback_level() {
  local path="${RADIOBOX_KITCHEN_ALSA_PATH:-}"
  [ -n "$path" ] || return 0
  # "hw:0,0" → card index "0".
  local card="${path#hw:}"; card="${card%%,*}"
  case "$card" in ''|*[!0-9]*) card=0 ;; esac
  for _ in $(seq 1 20); do
    if amixer -c "$card" sget Master >/dev/null 2>&1; then
      amixer -c "$card" sset Master 100% unmute >/dev/null 2>&1 || true
      for ctl in Speaker PCM Front Headphone; do
        amixer -c "$card" sset "$ctl" 100% unmute >/dev/null 2>&1 || true
      done
      echo "radiobox-pipewire: enabled playback on card $card (Master unmuted @100%)"
      return 0
    fi
    sleep 1
  done
  echo "radiobox-pipewire: note — playback 'Master' control not found on card '$card' (no local speaker?)" >&2
}
( relax_socket_perms; sleep 5; set_xvf_pcm_level; set_kitchen_mic_capture_level; set_kitchen_playback_level; set_default_kitchen ) &

# Start from clean WirePlumber state (ephemeral here anyway; removes any in-life
# cache that could re-apply a stale per-device suspend timeout).
export XDG_STATE_HOME=/tmp/xdg-state
rm -rf "$XDG_STATE_HOME/wireplumber" /root/.local/state/wireplumber 2>/dev/null || true
mkdir -p "$XDG_STATE_HOME"

# Disable node idle-suspend ENGINE-WIDE by removing the suspend hook from the
# `main` profile. WirePlumber 0.5.8 does NOT reliably honour
# `session.suspend-timeout-seconds = 0` (the node still suspends after the 5 s
# default — confirmed on UTM; Arch [SOLVED] id=309630), and the
# `wireplumber.profiles` override only takes effect in the MAIN conf, not a
# .conf.d drop-in (profile resolution reads the main conf). With suspend off the
# ALSA device stays busy/running, so a short voice cue (boop/ack ~0.4 s) after
# silence is not lost to a device resume (PipeWire #3597) and the A10 amp never
# sleeps (gate-1.4). The file is fresh from the image each start, so this insert
# never accumulates. Match the default `main = {` profile only (not main-*).
WP_MAIN_CONF=/usr/share/wireplumber/wireplumber.conf
if grep -q '^  main = {$' "$WP_MAIN_CONF" 2>/dev/null; then
  sed -i '/^  main = {$/a\    hooks.node.suspend = disabled' "$WP_MAIN_CONF"
  echo "radiobox-pipewire: disabled WirePlumber node-suspend hook (main profile)"
else
  echo "radiobox-pipewire: WARNING — could not find 'main' profile to disable suspend hook" >&2
fi

# Create all daemon-owned files world-accessible. PipeWire creates its native
# socket (pipewire-0/-manager) requesting mode 0777 but subject to the umask, so
# the default 022 yields 0755 (no write bit for others) → non-root producers get
# `pw_context_connect() failed: Permission denied`. A one-shot chmod loses a race
# (the daemon RE-creates the socket during startup, reverting to 0755), so set the
# umask instead: every socket the daemon (re)creates comes up 0777. This is the
# single-trusted-host model (relax_socket_perms above is now belt-and-braces).
umask 000

# WirePlumber needs a session bus; run the whole stack under one. `wait -n` exits
# if any daemon dies so systemd restarts the unit (Restart=on-failure) rather
# than running degraded.
exec dbus-run-session -- bash -c '
  pipewire &
  pipewire-pulse &
  wireplumber &
  wait -n
'
