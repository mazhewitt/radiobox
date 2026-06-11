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
BODY="{\"event\":\"${PLAYER_EVENT}\"}"
# Resolver: drives the AirPlay session lifecycle + zone routing.
curl -s --max-time 5 -X POST "http://127.0.0.1:3000/spotify/event" \
  -H 'content-type: application/json' -d "$BODY" >/dev/null 2>&1
# Orchestrator: keeps current_provider truthful for app-started Spotify so
# the listen-window barge-in pauses the right provider.
curl -s --max-time 5 -X POST "http://127.0.0.1:8080/spotify/event" \
  -H 'content-type: application/json' -d "$BODY" >/dev/null 2>&1
exit 0
