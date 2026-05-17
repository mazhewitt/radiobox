# Spotify Web API refresh_token on the Pi is revoked — re-OAuth needed

Status: needs-triage
Reported: 2026-05-17
Reporter: mazda (observed during `wire-xvf3800-mic` Spotify AEC test)

## Symptom

Voice command "hey jarvis, stop spotify" returned a Piper TTS
confirmation but the orchestrator logged:

```
WARN spotify: play_spotify dispatch aborted — client degraded
  reason="refresh HTTP 400 Bad Request:
   {\"error\":\"invalid_grant\",\"error_description\":\"Refresh token revoked\"}"
```

The `/var/lib/radiobox/spotify/spotify-token.json` file present on
the Pi (client_id `7167db35…`, scopes user-modify/read-playback-state)
was created 2026-05-16 and revoked sometime before 2026-05-17 ~20:15.
Cause not nailed down — possibly Spotify revokes older refresh tokens
when newer ones are issued, possibly the user signed out of the dev
app session somewhere. In any case, it's dead.

Voice control of Spotify is therefore offline. librespot Connect
playback from the user's phone still works — this is *only* about the
orchestrator's Web API client.

## Fix

Re-run the PKCE OAuth bootstrap and ship the fresh token to the Pi:

```
CLIENT_ID=7167db359b9e42eebc37e832257da5b0 PI_HOST=mazhewitt@radiobox-pi \
  make spotify-auth
```

This opens a browser, you sign in with the kitchen Spotify account
(NOT a personal one — refresh_token must match the account librespot
is also authed against, otherwise Spotify Web API can't see the
device), grants the requested scopes, and the token gets scp'd into
`/var/lib/radiobox/spotify/spotify-token.json` on the Pi. The
orchestrator picks it up on next restart (or possibly on next call
— SpotifyClient may re-read on each API hit).

Estimated time: ~2 minutes interactive.

## Triage notes

- This is unrelated to the XVF3800 cutover work. It's a stale-token
  hygiene issue that surfaced because we ran a full Spotify-path test
  for the first time in a while. Would have failed equally on the C50.
- Worth checking: do tokens always die after a day, or is this a
  one-off? If chronic, add an Ansible task that calls `make
  spotify-auth` non-interactively (via an offline-refresh flow) and
  surface clear errors in `make verify-pi`. If one-off, just re-auth
  and move on.
- The orchestrator's startup log shows another `SpotifyClient
  degraded` warning at boot with a placeholder path
  (`/tmp/__radiobox_aggregate_dummy_spotify_token`). That's a
  separate aggregator-init dummy check unrelated to the real client;
  worth confirming it's not a misleading red herring during real
  failures.

## Acceptance

- `hey jarvis, stop spotify` (while Spotify is playing via librespot
  Connect from the user's phone) pauses playback successfully.
- Orchestrator log shows `playback_control provider branch action="stop"
  provider=Spotify` and a successful HTTP 200 from the Spotify Web API.
- No `Refresh token revoked` warnings on next 24 h of operation.
