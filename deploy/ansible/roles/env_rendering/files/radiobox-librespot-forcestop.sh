#!/usr/bin/env bash
# Host-side force-stop oneshot for the kitchen Spotify Connect speaker.
#
# Driven by radiobox-librespot-forcestop.path, which watches the sentinel the
# orchestrator container drops when a user-initiated voice "stop"/"pause" finds
# the Spotify Web API client `Degraded` (refresh token revoked). In that state
# every Web API stop/pause fails before leaving the box, but librespot keeps
# playing the loaded context autonomously — so the speaker is "stuck on" with no
# voice recourse (stop-speaker-when-spotify-degraded).
#
# A bare `systemctl restart radiobox-librespot` drops the Connect session and
# stops playback while the device re-registers and stays usable — the documented
# manual workaround, now automated. This is RESTART-ONLY: unlike the reclaim
# oneshot it does NOT restore any credential blob. A degraded *token* does not
# corrupt librespot's cache (that is a device *takeover*, handled by reclaim on
# DeviceNotFound), so a restore would be wrong here (D1/D3). Keep this trigger
# and its sentinel DISTINCT from reclaim so a degraded token never causes a
# credential restore.
#
# Privilege separation: the orchestrator runs unprivileged in its own container
# and cannot restart a host unit. It only drops the sentinel; this host oneshot
# does the privileged restart.
set -euo pipefail

SENTINEL="/var/lib/radiobox/reclaim/forcestop.request"
COOLDOWN_MARKER="/var/lib/radiobox/reclaim/.last-forcestop"
COOLDOWN_SECS=30

log() { echo "radiobox-librespot-forcestop: $*"; }

# Always consume the sentinel on the way out so a stale request can't re-fire
# the path unit in a loop, regardless of which branch we take.
cleanup() { rm -f "$SENTINEL"; }
trap cleanup EXIT

now="$(date +%s)"

# Cooldown guard: refuse to restart librespot more than once per COOLDOWN_SECS,
# so a burst of sentinels (a user mashing "stop") can't storm the unit. The
# librespot unit's StartLimit* is the backstop.
if [ -f "$COOLDOWN_MARKER" ]; then
  last="$(cat "$COOLDOWN_MARKER" 2>/dev/null || echo 0)"
  if [ $(( now - last )) -lt "$COOLDOWN_SECS" ]; then
    log "within cooldown ($(( now - last ))s < ${COOLDOWN_SECS}s) — skipping restart"
    exit 0
  fi
fi

systemctl restart radiobox-librespot.service
# Record the cooldown only after a successful restart, so a crash during the
# restart can't block the next legitimate force-stop for COOLDOWN_SECS (mirrors
# the reclaim oneshot's ordering, critic S2).
echo "$now" > "$COOLDOWN_MARKER"
log "restarted radiobox-librespot — Connect session dropped, autonomous playback stopped"
