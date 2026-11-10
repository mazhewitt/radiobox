#!/usr/bin/env bash
# record_voice_session.sh — record a labelled raw voice session from a radiobox
# host's XVF3800 and pull the WAV back to this machine
# (.scratch/family-voice-recognition-gap/01, Plan A item 1).
#
# Usage: record_voice_session.sh <label> <duration>
#   <duration> is minutes (e.g. 10) or seconds with an `s` suffix (e.g. 10s).
#
# Env:
#   RADIOBOX_PI_HOST            target host (default radiobox-pi)
#   RADIOBOX_PI_SSH_USER        ssh user (default mazhewitt)
#   RADIOBOX_VOICE_SESSIONS_DIR output root (default
#                               /usr/local/var/radiobox/turn-audit/voice-sessions,
#                               beside earlier session audio and user-writable;
#                               /usr/local/var/radiobox itself is root-owned)
#   RADIOBOX_VOICE_SESSION_DATE date in the folder name (default today, YYYY-MM-DD)
#
# The box is DEAF while recording: radiobox-wakeword.service is stopped first
# and restarted from an EXIT/INT/TERM trap, so it comes back on success, on a
# failed recording and on Ctrl-C. While restarting, INT/TERM are IGNORED (and
# the ignore is inherited by the restart ssh), so a second Ctrl-C cannot kill
# the restart; a restart that still fails makes the script exit non-zero.
#
# Capture fidelity: the radiobox-pipewire container owns the XVF card
# exclusively, so nothing may open the ALSA device directly (arecord on
# hw:CARD=Array, as xvf_aec_measure.sh does, would fight the engine) and no
# second PipeWire may be started (pi-pipewire-xvf-reenumeration-spinloop).
# Instead pw-record runs as a client of the EXISTING engine (podman exec into
# radiobox-pipewire) on the same `kitchen_mic` source the wakeword loop opens
# through its `kitchen_capture` PCM, at the same 16 kHz / 2 channels. On a
# hardware-AEC host L is the AEC'd beamform the detector scores and R the AEC
# residual — replay channel L. Audio is written only under the output root,
# never into the repo.

set -euo pipefail

usage() {
  echo "Usage: $0 <label> <duration>   (duration: minutes, or <n>s for seconds)" >&2
  echo "  label: letters, digits, '-' and '_' only" >&2
  exit 2
}

label="${1:-}"
duration="${2:-}"
[[ "$label" =~ ^[A-Za-z0-9_-]+$ ]] || usage
if [[ "$duration" =~ ^([0-9]+)s$ ]]; then
  secs="${BASH_REMATCH[1]}"
elif [[ "$duration" =~ ^[0-9]+$ ]]; then
  secs=$((duration * 60))
else
  usage
fi
(( secs > 0 )) || usage

host="${RADIOBOX_PI_HOST:-radiobox-pi}"
user="${RADIOBOX_PI_SSH_USER:-mazhewitt}"
root="${RADIOBOX_VOICE_SESSIONS_DIR:-/usr/local/var/radiobox/turn-audit/voice-sessions}"
date="${RADIOBOX_VOICE_SESSION_DATE:-$(date +%Y-%m-%d)}"
target="$user@$host"
dest_dir="$root/$date-$label"
dest="$dest_dir/$label.wav"
remote_wav="/tmp/voice-session-$label.wav"
# A live WAV holds at least ~1 s of 16 kHz stereo s16 after its 44-byte
# header; pw-record leaves a header-only file when it never links to the node.
min_wav_bytes=$((16000 * 2 * 2 + 44))

# Every ssh/scp has a bounded wait: the Pi's WiFi is marginal and the
# recording channel is quiet for minutes, so a dead link must surface in ~1 min
# rather than at the TCP keepalive (and the box must not stay deaf behind it).
SSH_OPTS=(-o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=4 -o BatchMode=yes)

echo "Session $label -> $dest" >&2

if ! ssh "${SSH_OPTS[@]}" "$target" true; then
  echo "ERROR: $target is not reachable; nothing was stopped." >&2
  exit 1
fi

mkdir -p "$dest_dir"

restart_wakeword() {
  local status=$?
  trap - EXIT
  # Ignore (not default) INT/TERM: the ignore is inherited by the ssh below, so
  # a second Ctrl-C while the restart is in flight cannot kill it.
  trap '' INT TERM
  echo "Restarting radiobox-wakeword.service on $host ..." >&2
  if ! ssh "${SSH_OPTS[@]}" "$target" "sudo systemctl start radiobox-wakeword.service"; then
    echo "WARNING: could not restart radiobox-wakeword.service on $host — the box is DEAF; start it by hand!" >&2
    status=1
  fi
  ssh "${SSH_OPTS[@]}" "$target" "sudo rm -f $remote_wav; sudo podman exec radiobox-pipewire rm -f $remote_wav" >/dev/null 2>&1 || true
  exit "$status"
}
trap restart_wakeword EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

echo "Stopping radiobox-wakeword.service on $host — the box is deaf until recording ends." >&2
ssh "${SSH_OPTS[@]}" "$target" "sudo systemctl stop radiobox-wakeword.service"

echo "Recording ${secs}s from kitchen_mic (16 kHz, 2 ch, s16) as '$label' ..." >&2
rc=0
ssh "${SSH_OPTS[@]}" "$target" "sudo podman exec radiobox-pipewire timeout $secs pw-record --target kitchen_mic --rate 16000 --channels 2 --format s16 $remote_wav" || rc=$?
# timeout(1) ending the recording (124) is the normal path.
if [[ $rc -ne 0 && $rc -ne 124 ]]; then
  echo "ERROR: recording failed (rc=$rc)." >&2
  exit 1
fi

ssh "${SSH_OPTS[@]}" "$target" "sudo podman cp radiobox-pipewire:$remote_wav $remote_wav && sudo chmod 644 $remote_wav"
scp "${SSH_OPTS[@]}" "$target:$remote_wav" "$dest"

size=$(wc -c < "$dest" | tr -d ' ')
if (( size < min_wav_bytes )); then
  rm -f "$dest"
  echo "ERROR: no audio captured (${size} bytes) — is kitchen_mic present? (XVF re-enumerated?)" >&2
  exit 1
fi

echo "Saved $dest (${size} bytes)" >&2
exit 0
