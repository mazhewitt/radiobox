#!/usr/bin/env bash
# Host-side reclaim oneshot for the kitchen Spotify Connect device.
#
# Driven by radiobox-librespot-reclaim.path, which watches the sentinel the
# orchestrator container drops when a user-initiated Spotify play (or the
# explicit reclaim voice command) finds that `Radiobox` has been taken over by
# another household account via the LAN Spotify Connect picker.
#
# A zeroconf takeover OVERWRITES librespot's cached credentials.json with the
# foreign account's blob, so a bare `systemctl restart` would just reconnect as
# the hijacker. This restores a known-good kitchen credential blob into the
# librespot cache volume FIRST, then restarts librespot so it re-authenticates
# as the kitchen account, re-registers `Radiobox`, and evicts the foreign
# session (reclaim-kitchen-spotify-speaker design D1/D2b).
#
# Privilege separation: the orchestrator runs unprivileged in its own container
# and cannot restart a host unit or write the host-owned cache volume. It only
# drops the sentinel; this host oneshot does the privileged work.
set -euo pipefail

SENTINEL="/var/lib/radiobox/reclaim/reclaim.request"
COOLDOWN_MARKER="/var/lib/radiobox/reclaim/.last-reclaim"
COOLDOWN_SECS=30
BLOB="/var/lib/radiobox/spotify/librespot-kitchen-credentials.json"
CACHE_VOLUME="radiobox-librespot-cache"
# Restart-completion stamp, shared with the force-stop oneshot. Written after
# `systemctl restart` returns; the orchestrator's re-registration probe only
# accepts a device once this stamp postdates its signal, so the dying
# pre-restart librespot re-registering mid-shutdown can't satisfy the poll
# (librespot-drift-auto-recovery D2).
STAMP="/var/lib/radiobox/reclaim/librespot-restart.stamp"

log() { echo "radiobox-librespot-reclaim: $*"; }

# Always consume the sentinel on the way out so a stale request can't re-fire
# the path unit in a loop, regardless of which branch we take.
cleanup() { rm -f "$SENTINEL"; }
trap cleanup EXIT

now="$(date +%s)"

# Cooldown guard: refuse to restart librespot more than once per COOLDOWN_SECS,
# so a burst of sentinels (auto-reclaim retries, rapid voice commands) can't
# storm the unit. The librespot unit's StartLimit* is the backstop.
if [ -f "$COOLDOWN_MARKER" ]; then
  last="$(cat "$COOLDOWN_MARKER" 2>/dev/null || echo 0)"
  if [ $(( now - last )) -lt "$COOLDOWN_SECS" ]; then
    log "within cooldown ($(( now - last ))s < ${COOLDOWN_SECS}s) — skipping restart"
    exit 0
  fi
fi

if [ ! -f "$BLOB" ]; then
  log "kitchen credential blob missing at $BLOB — cannot reclaim." >&2
  log "provision 'librespot_kitchen_credentials' in pi.sops.yml (see env_rendering)." >&2
  exit 1
fi

# Resolve the named volume's host mountpoint and restore the kitchen blob over
# the (possibly hijacked) live credentials.json before the restart.
mountpoint="$(podman volume inspect "$CACHE_VOLUME" --format '{{ .Mountpoint }}')"
if [ -z "$mountpoint" ] || [ ! -d "$mountpoint" ]; then
  log "could not resolve mountpoint for volume $CACHE_VOLUME — is librespot deployed?" >&2
  exit 1
fi

install -o root -g root -m 600 "$BLOB" "$mountpoint/credentials.json"
log "restored kitchen credentials into $CACHE_VOLUME"

systemctl restart radiobox-librespot.service
# `systemctl restart` returns only after the old process is gone and the new
# one is started — stamp that completion for the orchestrator's probe.
date +%s > "$STAMP"
# Record the cooldown only after a successful restart, so a crash during the
# restore/restart can't block the next legitimate reclaim for COOLDOWN_SECS
# (critic S2).
echo "$now" > "$COOLDOWN_MARKER"
log "restarted radiobox-librespot — librespot will re-auth as the kitchen account"
