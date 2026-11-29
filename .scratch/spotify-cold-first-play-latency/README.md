# Spotify first-play cold latency may need a keep-alive ping

Status: needs-info (re-triaged 2026-06-14 — deferred by design; no observed complaint)

## Triage (2026-06-14)

Confirmed: there is still NO per-phase timing instrumentation on the play_spotify
path (no `spotify.token_refresh` / `.search` / `.devices` / `.transfer` / `.play`
spans), and the Ollama keep-alive pattern it would mirror still exists in
`server.rs`. The issue itself says "wait for a real complaint before instrumenting"
— that gate has not been met. **Next step when picked up:** add the five per-phase
spans first, collect 50+ cold + 50+ warm samples; ship the 4-min `GET
/v1/me/player/devices` keep-alive only if the cold-vs-warm delta exceeds ~1s.
Lower priority than [[spotify-refresh-token-revoked]] (a confirmed outage). Stays
needs-info.
Reported: 2026-05-15
Reporter: mazda (parked as 13.2 at the close of `openspec/changes/add-spotify-playback`)

## What

The first `play_spotify` of a session pays for several cold-start costs at once:

1. **Access-token refresh.** The cached access token has a 1-hour TTL. After an idle gap, the orchestrator refreshes via `POST /api/token` on the next call (or proactively when ≤5 minutes remain). Cost: one extra HTTPS round trip to `accounts.spotify.com` before any user-facing API call.
2. **librespot device wake.** If the Connect device hasn't been touched in a while, the first `PUT /v1/me/player` to transfer playback to it can hang briefly while librespot wakes up the ALSA pipeline.
3. **Spotify Web API cold path** — search → devices → transfer → play is 3–4 HTTPS round trips, none of which were warm.

The S4 ship doesn't measure this end-to-end. We pay it on every first play after an idle gap (likely several times a day in a kitchen install) and the user perception is "the song takes a beat to start." Whether that "beat" is annoying enough to fix is unknown.

## Plausible fix if it's annoying

Mirror the Ollama keep-alive pattern (`server.rs` — pings `/api/generate` every 180s to refresh the keep-alive timer). For Spotify:

- Background task pings `GET /v1/me/player/devices` every 4 minutes.
- Reuses the same access-token refresh path, so the access token also stays warm.
- `GET devices` is the cheapest authenticated call in the API and has no side effects.
- The librespot side may need its own keep-alive too — unclear whether `GET devices` is enough to keep the Connect endpoint warm. Spike before committing.

Estimated cost: minimal (a few hundred bytes / 4 min over WireGuard). Estimated saving: 200–500ms off the first play, plus more predictable latency.

## Signal to measure first

Before adding the ping, instrument the existing `play_spotify` dispatch with timing spans broken down by phase:

- `spotify.token_refresh` — only present when a refresh actually fired.
- `spotify.search`
- `spotify.devices`
- `spotify.transfer`
- `spotify.play`

Stash 50+ first-play samples and 50+ warm-play samples from real usage. If the cold-vs-warm delta is <300ms, this is a non-issue and the keep-alive ping is overengineering. If it's >1s, ship the ping.

## Why this isn't urgent

The user perceives playback start as "music begins" which librespot handles end-to-end after the play call returns 204. Latency is unlikely to be the bottleneck — Spotify's own clients pay the same warmup costs and feel fine. Wait for a real complaint before instrumenting.

## Where it lives

- `crates/radiobox-orchestrator/src/spotify/mod.rs` — `SpotifyClient`, token refresh logic.
- `crates/radiobox-orchestrator/src/server.rs` — Ollama keep-alive pattern to mirror.

## 2026-11-29: the slow Spotify turns in November were device reclaims, not token warm-up

From the Pi's logs, 2026-11-01 to 2026-11-29 (32 Spotify turns): 25 took 2.5 s or less
(median about 1.5 s). Four took 13.9 to 18.7 s: 11-03 10:14, 11-08 16:34, 11-19 22:07
and 11-29 11:14. All four logged `reclaim: signalled host reclaim trigger` and
`re-registered` 12 to 18 s later: "Radiobox" was missing from the account's device
list, so librespot was restarted before the play. Idle time alone does not explain it
(a play after three idle days on 11-23 did not reclaim). The other three slow turns
(about 9 s) were refused plays, see `.scratch/spotify-track-play-refused-silent/`.

So the keep-alive ping this issue proposes would not have helped any of them. If slow
first plays are to be fixed, the question is why the device drops off the list
(`.scratch/librespot-connect-session-drift/`), and whether the box should say
something while it reclaims. Status left as it is.

