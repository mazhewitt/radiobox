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
# Separately, and NOT a drift signature (2026-12-24): Spotify refusing audio
# keys on a healthy session. librespot logs `Unable to load key` for every
# track and skips it in silence, and sends no player event, so nothing else can
# see it. A restart did not cure it, so the matcher reports `REFUSED` rather
# than `FIRE`: the orchestrator is told, and says so aloud; librespot is left
# alone. See .scratch/spotify-key-refusal-announcement.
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
# signature cannot thrash the unit (the unit's restart backoff is the backstop).
#
# WHO WATCHES THE WATCHER
#
# This unit inherited the exact property it exists to fix. librespot drifts off
# the Connect session while staying `active (running)`, so systemd cannot see
# it — and so did this watcher, three times, for three unrelated reasons, each
# found by hand during a user-reported outage:
#
#   1. a deploy rewrote this file while the host kept executing the old awk;
#   2. mawk buffered its input and never executed the program at all (below);
#   3. the matcher stopping while the producer keeps writing — bash waits on the
#      whole pipeline, so the script blocks rather than reaching its `exit 1`.
#
# All three left a live process and a green unit, and a broken watcher looks
# exactly like a healthy one that has had nothing to do. So the watcher asserts
# its own liveness: the matcher emits an ALIVE beat from inside the awk program
# on every tick it processes, and the restart loop turns each beat into a
# systemd watchdog ping (notify_alive). A beat is impossible to produce in any
# of the broken states, so systemd restarts the unit when they stop — and
# `verify-pi` can assert a recent ping instead of merely `active`.
# See .scratch/driftwatch-liveness-not-observable.
#
# Note on #3, measured on systemd 257 rather than assumed: bash really does wait
# for every pipeline member, so a stopped matcher blocks the script — BUT the
# shipped producer notices. `journalctl -f` exits when its reader goes away, so
# a hard-KILLED matcher collapses the pipeline and the `exit 1` below fires
# within a second. That recovery belongs to journalctl, not to this script, and
# it does nothing for the case that actually caused the outage: a matcher that
# is alive and simply not executing. Nothing downstream of it can tell. Hence
# the heartbeat.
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
# Key refusals: this many refused tracks in a row, none loading in between.
# Over the 30 days to 2026-12-26 there were 2 isolated refusals, and 115 in the
# one outage, which this reports 26s in.
REFUSED_TRACKS="${DRIFTWATCH_REFUSED_TRACKS:-3}"
# A longer gap than this between refusals ends the run. Refused tracks are
# skipped every 10-25s, so a gap means playback stopped; if it is tried again
# and still refused, that is worth saying again.
REFUSED_GAP_SECS="${DRIFTWATCH_REFUSED_GAP_SECS:-120}"
# While refusals carry on without such a gap, say so again this often: whoever
# asks for music half an hour in may not have heard the first announcement.
REFUSED_REPEAT_SECS="${DRIFTWATCH_REFUSED_REPEAT_SECS:-600}"
# Refusals older than this are replayed history (see stream), not news.
REFUSED_STALE_SECS=60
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
# completes, and `REFUSED <epoch>` for a run of refused audio keys. Each signature's state resets after it fires so one wedge episode
# emits one FIRE (the cooldown guard in the restart loop is the cross-episode
# backstop). Substring matching via index() keeps the dealer pattern's
# apostrophe out of any regex/quoting layer and works on any POSIX awk.
matcher() {
  "${AWK[@]}" -v n="$REAUTH_THRESHOLD" -v w="$WINDOW_SECS" -v s="$STRANDED_SECS" \
      -v t="$TICK_SECS" -v rn="$REFUSED_TRACKS" -v rg="$REFUSED_GAP_SECS" \
      -v rr="$REFUSED_REPEAT_SECS" '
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
        # Liveness beat. Emitted from inside the awk PROGRAM, so it proves the
        # program is executing — not merely that the process exists and is
        # reading, which is the distinction the mawk buffering bug turned on
        # (awk was alive, reading one tick per 30s, and running none of it).
        # The restart loop turns each of these into a systemd watchdog ping;
        # see notify_alive() below.
        print "ALIVE", ts
        fflush()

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

      # Key refusals. One such line per refused track, whether the key request
      # was answered with an error or timed out. A run is reported at its rn-th
      # refusal, then every rr seconds for as long as it lasts.
      if (index($0, "Unable to load key") > 0) {
        if (refused_at != "" && ts - refused_at > rg) refused = 0
        refused_at = ts
        refused++
        if (refused == rn || (refused > rn && ts - said >= rr)) {
          said = ts
          print "REFUSED", ts
          fflush()
        }
        next
      }
      if ($0 ~ /\([0-9]+ ms\) loaded$/) {
        refused = 0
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
  # ALIVE beats share the matcher's stdout, so select the FIRE lines — `--check`
  # answers "did a drift signature fire", not "is the matcher breathing".
  fired="$(matcher | grep '^FIRE ' || true)"
  if [ -n "$fired" ]; then
    first="${fired%%$'\n'*}"   # FIRE <epoch> <signature>
    rest="${first#FIRE }"
    log "drift signature ${rest##* } detected at ${rest%% *}"
    exit 0
  fi
  exit 1
fi

# Same, for key refusals: prints the epoch of each report, exits 0 iff any.
if [ "${1:-}" = "--check-refusals" ]; then
  matcher | sed -n 's/^REFUSED //p' | grep .
  exit
fi

# Periodic clock for signature C, merged into the journal stream. Line writes
# this short are atomic on a pipe, so ticks cannot corrupt a journal line.
#
# The first tick is emitted immediately, before the first sleep. It carries the
# unit's READY=1 (see notify_alive), so `systemctl restart` during a deploy
# returns at once instead of blocking a whole tick period; it also lets a
# stranding replayed out of the journal be actioned without waiting for the
# next tick. It may race ahead of journalctl's replayed history, which is
# harmless — `closed` is simply still unset when it arrives.
ticker() {
  while :; do
    printf '%s DRIFTWATCH_TICK\n' "$(date +%s)"
    sleep "$TICK_SECS"
  done
}

# systemd watchdog heartbeat, driven by the matcher's ALIVE beats.
#
# This is the whole point of the liveness work: `ActiveState=active` has been
# wrong three times for three unrelated reasons (a stale process left running
# by a deploy, mawk never executing the program, and the matcher stopping while
# bash waits on the rest of the pipeline). Every one of them left a live
# process and a green unit. A ping that originates inside the awk program
# cannot be produced by any of those states, so silence becomes a signal
# systemd can act on — it kills the unit at WatchdogSec and restarts it.
#
# NOTIFY_SOCKET is set by systemd for any unit with Type=notify or WatchdogSec.
# Unset means `--check`, a hand-run, or a test, where notifying would fail on
# every tick — so this is a no-op there.
#
# The ping is sent from the restart loop, which bash runs as a pipeline
# subshell, and systemd-notify is a child of that. Neither is the main PID, so
# the unit needs NotifyAccess=all; the implicit default of `main` (which
# WatchdogSec alone would select) silently drops every ping and the watcher
# restart-loops. Verified against systemd 257.
notified=""
notify_alive() {
  [ -n "${NOTIFY_SOCKET:-}" ] || return 0
  if [ -z "$notified" ]; then
    # READY=1 gates the unit reaching `active`, so under Type=notify
    # `ActiveState=active` finally means "the matcher has executed at least
    # once" rather than "a bash process exists". Latched only on success, so a
    # transient failure retries on the next tick instead of stranding the unit
    # in `activating` until TimeoutStartSec.
    if systemd-notify --ready WATCHDOG=1; then
      notified=1
    fi
  else
    systemd-notify WATCHDOG=1 || true
  fi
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
stream | matcher | while read -r kind fire_ts sig; do
  # Every matcher line is proof of life, whether or not it is a detection.
  notify_alive
  if [ "$kind" = "REFUSED" ]; then
    age=$(( $(date +%s) - fire_ts ))
    if [ "$age" -gt "$REFUSED_STALE_SECS" ]; then
      log "ignoring key refusals at ${fire_ts}: ${age}s old, replayed from the journal"
    elif curl -sf --max-time 5 -X POST "http://127.0.0.1:8080/spotify/event" \
      -H 'content-type: application/json' \
      -d '{"event":"keys_refused","cause":"driftwatch"}' >/dev/null 2>&1; then
      log "told the orchestrator Spotify is refusing keys (${REFUSED_TRACKS} tracks in a row, at ${fire_ts})"
    else
      log "Spotify is refusing keys (at ${fire_ts}) but the orchestrator could not be told"
    fi
    continue
  fi
  [ "$kind" = "FIRE" ] || continue

  now="$(date +%s)"
  if [ -f "$COOLDOWN_MARKER" ]; then
    last="$(cat "$COOLDOWN_MARKER" 2>/dev/null || echo 0)"
    if [ $(( now - last )) -lt "$COOLDOWN_SECS" ]; then
      log "drift signature ${sig} at ${fire_ts} but within cooldown ($(( now - last ))s < ${COOLDOWN_SECS}s) — not restarting"
      continue
    fi
  fi
  log "drift signature ${sig} at ${fire_ts} — restarting radiobox-librespot"
  restart_ok=""
  systemctl restart radiobox-librespot.service && restart_ok=1
  echo "$now" > "$COOLDOWN_MARKER"
  log "restarted radiobox-librespot after drift detection (signature ${sig})"
  # Tell the orchestrator, so it can resume Spotify playback the restart
  # interrupted (spotify-autoresume-after-driftwatch-restart). Only after a
  # successful restart. Fire-and-forget: capped at 5s, output discarded, and a
  # failure never affects this loop.
  if [ -n "$restart_ok" ]; then
    curl -s --max-time 5 -X POST "http://127.0.0.1:8080/spotify/event" \
      -H 'content-type: application/json' \
      -d '{"event":"restarted","cause":"driftwatch"}' >/dev/null 2>&1 || true
    log "notified orchestrator of the driftwatch restart"
  fi
done
set -e

# Reached only if journalctl or the matcher died. The unit previously stayed
# "active (running)" forever in that state with nothing actually watching.
log "input stream ended — exiting so systemd restarts the watcher"
exit 1
