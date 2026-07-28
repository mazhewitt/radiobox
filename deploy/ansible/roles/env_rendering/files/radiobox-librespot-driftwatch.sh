#!/usr/bin/env bash
# Host-side proactive drift watcher for the librespot Connect receiver
# (librespot-drift-auto-recovery D1).
#
# librespot is an upstream image (giof71/librespot) we don't control: no
# /health endpoint, no heartbeat file, no in-container probe can see Connect
# session drift — the process stays alive and the device often stays listed.
# The one free, drift-specific signal is librespot's own journal: a wedged
# session shows a rapid re-authentication loop (`Authenticated as` every few
# seconds) co-occurring with `dealer ... channel closed` errors (captured live
# 2026-07-11, see .scratch/librespot-connect-session-drift).
#
# This watcher follows the radiobox-librespot journal and, when it sees at
# least DRIFTWATCH_REAUTH_THRESHOLD re-authentications within
# DRIFTWATCH_WINDOW_SECS seconds with a dealer channel-closed error inside the
# same window, restarts radiobox-librespot — cooldown-guarded so a
# Spotify-side outage that mimics the signature cannot thrash the unit (the
# unit's own StartLimit* is the backstop). Healthy playback and the sparse
# `Connection to server closed` churn (single re-auths hours apart) do not
# match the signature.
#
# `--check` mode reads journal-shaped lines (epoch-seconds first field, e.g.
# `journalctl -o short-unix` output or a replayed fixture) from stdin and
# exits 0 iff the signature fires — this is the unit-testable matcher
# (deploy/_lib/tests/test_librespot_driftwatch.py runs it against the
# 2026-07-11 Loki capture).
set -euo pipefail

REAUTH_THRESHOLD="${DRIFTWATCH_REAUTH_THRESHOLD:-3}"
WINDOW_SECS="${DRIFTWATCH_WINDOW_SECS:-90}"
COOLDOWN_SECS="${DRIFTWATCH_COOLDOWN_SECS:-600}"
COOLDOWN_MARKER="${DRIFTWATCH_COOLDOWN_MARKER:-/var/lib/radiobox/reclaim/.last-driftwatch}"

log() { echo "radiobox-librespot-driftwatch: $*"; }

# Streaming matcher: reads lines whose first field is an epoch-seconds
# timestamp, emits `FIRE <epoch>` when the drift signature completes. The
# auth window resets after a fire so one wedge episode emits one FIRE (the
# cooldown guard in the restart loop is the cross-episode backstop).
# Substring matching via index() keeps the dealer pattern's apostrophe out of
# any regex/quoting layer and works on any POSIX awk.
matcher() {
  awk -v n="$REAUTH_THRESHOLD" -v w="$WINDOW_SECS" '
    {
      ts = int($1)
      if (index($0, "able to reply to dealer request: channel closed") > 0) {
        dealer = ts
        next
      }
      # Signature B (key starvation, captured live 2026-07-28): the session
      # drops mid-load and the audio-key request issued on the dead channel
      # times out, so the track decodes to nothing and playback is silently
      # broken. Only ONE re-auth per play attempt, so signature A never
      # reaches its threshold — this presentation went undetected through two
      # failed user turns. A lone unplayable track (region lock) also ends in
      # "end of stream" but has neither half, so it does not fire here.
      if (index($0, "Spirc shut down unexpectedly") > 0 ||
          index($0, "Broken pipe") > 0) {
        drop = ts
        next
      }
      if (index($0, "Audio key response timeout") > 0) {
        if (drop != "" && drop >= ts - w) {
          print "FIRE", ts
          fflush()
          drop = ""
        }
        next
      }
      if (index($0, "Authenticated as") > 0) {
        auths[++count] = ts
        while (head < count && auths[head + 1] < ts - w) head++
        if (count - head >= n && dealer != "" && dealer >= ts - w) {
          print "FIRE", ts
          fflush()
          head = count
        }
      }
    }
  '
}

if [ "${1:-}" = "--check" ]; then
  if matcher | grep -q '^FIRE'; then
    log "drift signature detected (>=${REAUTH_THRESHOLD} re-auths in ${WINDOW_SECS}s + dealer channel closed)"
    exit 0
  fi
  exit 1
fi

log "watching radiobox-librespot journal (threshold=${REAUTH_THRESHOLD} window=${WINDOW_SECS}s cooldown=${COOLDOWN_SECS}s)"

# -n 0: only new lines — history was either already acted on or predates this
# boot; replaying it could restart a healthy just-recovered receiver.
journalctl -u radiobox-librespot.service -o short-unix -f -n 0 | matcher | while read -r _fire fire_ts; do
  now="$(date +%s)"
  if [ -f "$COOLDOWN_MARKER" ]; then
    last="$(cat "$COOLDOWN_MARKER" 2>/dev/null || echo 0)"
    if [ $(( now - last )) -lt "$COOLDOWN_SECS" ]; then
      log "drift signature at ${fire_ts} but within cooldown ($(( now - last ))s < ${COOLDOWN_SECS}s) — not restarting"
      continue
    fi
  fi
  log "drift signature at ${fire_ts} — restarting radiobox-librespot"
  systemctl restart radiobox-librespot.service
  echo "$now" > "$COOLDOWN_MARKER"
  log "restarted radiobox-librespot after drift detection"
done
