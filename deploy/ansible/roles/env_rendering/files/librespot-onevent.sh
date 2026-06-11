#!/bin/sh
# librespot --onevent hook (pipewire-airplay-zones task 4.13).
#
# Forwards player lifecycle events to the resolver so Spotify content drives
# the AirPlay session + zone routing exactly like BBC content: 'playing'
# brings the living-room session up and routes the stream onto the active
# zone's sink; 'paused'/'stopped' tear the session down unless mpv still owns
# it. librespot runs with host networking; gluetun publishes the resolver on
# host loopback :3000. curl ships in the giof71 image.
#
# Installed to /etc/radiobox/ by env_rendering and mounted into the librespot
# container; librespot invokes it with the event in $PLAYER_EVENT.
case "${PLAYER_EVENT:-}" in
  playing|paused|stopped) ;;
  *) exit 0 ;;
esac
curl -s --max-time 5 -X POST "http://127.0.0.1:3000/spotify/event" \
  -H 'content-type: application/json' \
  -d "{\"event\":\"${PLAYER_EVENT}\"}" >/dev/null 2>&1
exit 0
