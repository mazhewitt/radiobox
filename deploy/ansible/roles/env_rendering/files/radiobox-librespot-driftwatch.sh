#!/usr/bin/env bash
# Host-side proactive drift watcher for the librespot Connect receiver
# (librespot-drift-auto-recovery D1).
#
# librespot is an upstream image (giof71/librespot) we don't control: no
# /health endpoint, no heartbeat file, no in-container probe can see Connect
# session drift — the process stays alive and the device often stays listed.
# The one free, drift-specific signal is librespot's own journal.
#
# Three signatures, all captured live on the Pi:
#
#   A (2026-07-11) — wedged reconnect loop: at least
#     DRIFTWATCH_REAUTH_THRESHOLD re-authentications within
#     DRIFTWATCH_WINDOW_SECS seconds, co-occurring with a
#     `dealer ... channel closed` error in the same window.
#
#   B (2026-07-28) — key starvation: the session drops mid-load
#     (`Spirc shut down unexpectedly` / `Broken pipe`) and the audio-key
#     request issued on the dead channel times out, so the track decodes to
#     nothing. Only ONE re-auth per play attempt, so A never reaches its
#     threshold.
#
#   C (2026-07-31) — stranded session: `Connection to server closed` with no
#     re-authentication within DRIFTWATCH_STRANDED_SECS. This is the dominant
#     presentation by a wide margin — over 30 days of production Loki, 34 of
#     34 closes were followed by no reconnect for over 120s (median ~1.8h,
#     worst 2.8 days). While stranded the process is alive but OFF the Connect
#     session, so `Radiobox` silently leaves the kitchen account's device list
#     and the next user turn gets "The kitchen speaker isn't online for
#     Spotify."
#
# Signature C needs a clock, not just a pattern: a stranded librespot emits
# NOTHING, so there is no journal line to trigger on. The watcher therefore
# interleaves a periodic `<epoch> DRIFTWATCH_TICK` line into the matcher's
# input. (An earlier revision of this file asserted the opposite — that the
# sparse `Connection to server closed` churn was benign background noise with
# re-auths hours apart. That claim came from a hand-authored fixture, not a
# capture, and the production journal contradicts it: the receiver does not
# come back on its own, it comes back when something pokes the dead socket.)
#
# Restarts are cooldown-guarded so a Spotify-side outage that mimics a
# signature cannot thrash the unit (the unit's own StartLimit* is the backstop).
#
# `--check` mode reads journal-shaped lines (epoch-seconds first field, e.g.
# `journalctl -o short-unix` output or a replayed fixture) from stdin and
# exits 0 iff a signature fires — this is the unit-testable matcher
# (deploy/_lib/tests/test_librespot_driftwatch.py runs it against the live
# captures for all three signatures).
set -euo pipefail

REAUTH_THRESHOLD="${DRIFTWATCH_REAUTH_THRESHOLD:-3}"
WINDOW_SECS="${DRIFTWATCH_WINDOW_SECS:-90}"
# Signature C. 300s sits far above the fastest recovery ever observed in 30
# days of production logs (190s) while keeping the stranded window short
# enough that a user turn almost never lands in it.
STRANDED_SECS="${DRIFTWATCH_STRANDED_SECS:-300}"
# Tick cadence. Bounds how far past STRANDED_SECS a restart can lag.
TICK_SECS="${DRIFTWATCH_TICK_SECS:-30}"
COOLDOWN_SECS="${DRIFTWATCH_COOLDOWN_SECS:-600}"
COOLDOWN_MARKER="${DRIFTWATCH_COOLDOWN_MARKER:-/var/lib/radiobox/reclaim/.last-driftwatch}"

log() { echo "radiobox-librespot-driftwatch: $*"; }

# The matcher has to run on a stream that NEVER ends, and awk implementations
# differ on whether they will do that.
#
# Debian and Raspberry Pi OS ship mawk, which does not execute the program at
# all until its input buffer fills — measured on the Pi at over 128KB (nothing
# runs at 128KB; it runs at 256KB). This stream carries a ~27-byte tick every
# TICK_SECS, about 0.9 bytes/sec, so mawk would need WEEKS of input before the
# first rule ever ran — and every deploy restarts this unit, resetting the
# count. `-W interactive` switches mawk to line-buffered reads.
#
# This is the bug that made the watcher useless in production while every test
# passed, through three revisions and a critic review: `--check` feeds a
# fixture FILE, stdin hits EOF, and EOF flushes the buffer. Only the live path
# is affected, and until 2026-08-01 nothing tested the live path.
#
# Captured on the Pi 2026-08-01: a stranding at 06:02:05Z that signature C
# should have caught at 06:07:05Z went undetected, and the 07:14Z turn got
# "The kitchen speaker isn't online for Spotify". Everything looked healthy —
# ticker alive, journalctl -f alive and delivering byte-for-byte, awk alive and
# reading one tick per 30s — because awk was reading and simply not running.
# Replaying that exact captured stream through `--check` fires correctly.
#
# It is input buffering, not a missing flush; proven without stdio by
# `mawk '{system("date +%s >>f")}'` fed one line a second, which stamps every
# record at EOF, while `mawk -W interactive` stamps them as they arrive.
#
# Only mawk gets the flag. BWK awk (macOS) and gawk read line-at-a-time
# already and both reject it. Identity, not flag-probing, because BWK awk
# accepts an unknown `-W` with only a warning and would then swallow the next
# argument as its program.
AWK=(awk)
awk_identity="$(awk -W version </dev/null 2>&1 || true)"
case "$awk_identity" in
  mawk*) AWK=(awk -W interactive) ;;
esac

# Streaming matcher: reads lines whose first field is an epoch-seconds
# timestamp, emits `FIRE <epoch> <signature>` when a drift signature
# completes. Each signature's state resets after it fires so one wedge episode
# emits one FIRE (the cooldown guard in the restart loop is the cross-episode
# backstop). Substring matching via index() keeps the dealer pattern's
# apostrophe out of any regex/quoting layer and works on any POSIX awk.
matcher() {
  "${AWK[@]}" -v n="$REAUTH_THRESHOLD" -v w="$WINDOW_SECS" -v s="$STRANDED_SECS" \
      -v t="$TICK_SECS" '
    {
      # A line whose first field is not an epoch would yield ts = 0 via int(),
      # which makes any later tick compute an enormous age and fire signature C
      # on a healthy receiver. journalctl -o short-unix puts the timestamp on
      # the FIRST line only, so a multi-line MESSAGE (or a torn write of a
      # >PIPE_BUF journal line) reaches us prefix-less. Also lets fixtures carry
      # `#` provenance comments.
      if ($1 !~ /^[0-9]+(\.[0-9]+)?$/) next
      ts = int($1)

      # Signature C, first half: the session went away. Held until either a
      # re-auth clears it or a tick finds it older than the threshold.
      if (index($0, "Connection to server closed") > 0) {
        closed = ts
        next
      }
      # Signature C, second half. Ticks are the only input that arrives while
      # librespot is stranded and silent.
      #
      # Upper bound as well as lower: both clocks here are CLOCK_REALTIME
      # (journal __REALTIME_TIMESTAMP and `date +%s`), so a forward NTP step
      # between the close and the next tick would otherwise present as an
      # arbitrarily old close and fire on a healthy receiver. A genuine
      # detection always lands within one tick of the threshold. A backward
      # step only delays detection, which is the safe direction.
      if (index($0, "DRIFTWATCH_TICK") > 0) {
        age = ts - closed
        if (closed != "" && age >= s && age <= s + 4 * t) {
          print "FIRE", ts, "C"
          fflush()
          closed = ""
        } else if (closed != "" && age > s + 4 * t) {
          # Implausible gap — almost certainly a clock step, not a stranding.
          # Re-anchor so a real stranding from here is still caught.
          closed = ts
        }
        next
      }

      if (index($0, "able to reply to dealer request: channel closed") > 0) {
        dealer = ts
        next
      }
      # Signature B (key starvation): the session drops mid-load and the
      # audio-key request issued on the dead channel times out, so the track
      # decodes to nothing and playback is silently broken. A lone unplayable
      # track (region lock) also ends in "end of stream" but has neither half,
      # so it does not fire here.
      if (index($0, "Spirc shut down unexpectedly") > 0 ||
          index($0, "Broken pipe") > 0) {
        drop = ts
        next
      }
      if (index($0, "Audio key response timeout") > 0) {
        if (drop != "" && drop >= ts - w) {
          print "FIRE", ts, "B"
          fflush()
          drop = ""
        }
        next
      }
      if (index($0, "Authenticated as") > 0) {
        # The session came back on its own — signature C is satisfied.
        closed = ""
        auths[++count] = ts
        while (head < count && auths[head + 1] < ts - w) head++
        if (count - head >= n && dealer != "" && dealer >= ts - w) {
          print "FIRE", ts, "A"
          fflush()
          head = count
        }
      }
    }
  '
}

if [ "${1:-}" = "--check" ]; then
  fired="$(matcher)" || fired=""
  if [ -n "$fired" ]; then
    first="${fired%%$'\n'*}"   # FIRE <epoch> <signature>
    rest="${first#FIRE }"
    log "drift signature ${rest##* } detected at ${rest%% *}"
    exit 0
  fi
  exit 1
fi

# Periodic clock for signature C, merged into the journal stream. Line writes
# this short are atomic on a pipe, so ticks cannot corrupt a journal line.
ticker() {
  while :; do
    sleep "$TICK_SECS"
    printf '%s DRIFTWATCH_TICK\n' "$(date +%s)"
  done
}

# Replay just enough history for signature C to see a stranding that began
# BEFORE the watcher started. `-n 0` (only new lines) was wrong here: `closed`
# starts unset, and a stranded librespot emits nothing further, so a watcher
# restarted mid-stranding could not fire until the NEXT close — median 1.8h
# away, worst case 2.8 days. That is not hypothetical: every deploy now
# restarts this unit (the whole point of the new notify), and the Pi was in
# exactly that state on 2026-07-31. The window is bounded to just over one
# detection period so we never replay an old, already-actioned episode, and
# `Authenticated as` clears `closed`, so a receiver that recovered inside the
# replayed window still does not fire.
stream() {
  ticker &
  local tick_pid=$!
  trap 'kill "$tick_pid" 2>/dev/null || true' EXIT
  journalctl -u radiobox-librespot.service -o short-unix -f \
    --since "-$(( STRANDED_SECS + 2 * TICK_SECS )) seconds"
}

log "watching radiobox-librespot journal (threshold=${REAUTH_THRESHOLD} window=${WINDOW_SECS}s stranded=${STRANDED_SECS}s tick=${TICK_SECS}s cooldown=${COOLDOWN_SECS}s)"

# errexit off around the pipeline so a dying journalctl reaches the explicit
# exit below rather than killing the script mid-pipe.
set +e
stream | matcher | while read -r _fire fire_ts sig; do
  now="$(date +%s)"
  if [ -f "$COOLDOWN_MARKER" ]; then
    last="$(cat "$COOLDOWN_MARKER" 2>/dev/null || echo 0)"
    if [ $(( now - last )) -lt "$COOLDOWN_SECS" ]; then
      log "drift signature ${sig} at ${fire_ts} but within cooldown ($(( now - last ))s < ${COOLDOWN_SECS}s) — not restarting"
      continue
    fi
  fi
  log "drift signature ${sig} at ${fire_ts} — restarting radiobox-librespot"
  systemctl restart radiobox-librespot.service
  echo "$now" > "$COOLDOWN_MARKER"
  log "restarted radiobox-librespot after drift detection (signature ${sig})"
done
set -e

# Reached only if journalctl or the matcher died. The unit previously stayed
# "active (running)" forever in that state with nothing actually watching.
log "input stream ended — exiting so systemd restarts the watcher"
exit 1
