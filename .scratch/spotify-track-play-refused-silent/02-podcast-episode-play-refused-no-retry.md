# A Spotify podcast finds its latest episode, Spotify refuses the play, and nothing starts

Status: ready-for-agent (the code and tests; one live check on the Pi is owed afterwards, as it was for tracks)
Priority: medium (every podcast request in November failed: 3 turns, all Hard Fork)
Reported: 2026-11-29
Reporter: claude (from the 2026-11-29 Spotify evidence pull for mazda)
Related: `01-track-play-refused-nothing-plays.md` (the same refusal for tracks, fixed 2026-11-27), spec `openspec/specs/spotify-playback`

## What happened (Pi, 2026-11-26, times UTC)

| Time | Heard | Outcome |
|---|---|---|
| 18:45:58 | "play the hard fork podcast on spotify" | show found (`spotify:show:44fllCS2FTFr2x2kjP9xeT`), resolved to its latest episode; `play returned 403 Restriction violated and librespot never reported playing — nothing started … kind="episode"`; spoken error; 9.1 s |
| 18:46:17 | "play hard fork on spotify" | the same; 9.3 s |
| 18:46:33 | "play the food programme" | gave up on Spotify |

## Cause

Spotify refuses a play that names one item in `uris` on this account. For tracks,
`01` added a retry: play the album as the context with the track as the offset
(`spotify/playback.rs:143-178`). The retry is tracks only (`matches!(kind, ContextKind::Track)`).
An episode is sent the same refused way (`ContextKind::Track | ContextKind::Episode` →
`{"uris": [uri]}`, line 130) and has no retry.

## Fix

When the episode came from a show (`resolve_show_episode`, `skills/spotify/play.rs:120`),
carry the show URI with it, as the track carries its album URI. On the 403 refusal,
retry once as `{"context_uri": <show>, "offset": {"uri": <episode>}}` and judge that
play the same way (`judge_play`). Log it as the track fallback does ("episode play
returned 403 … retrying as its show with the episode as the offset").

Consider sending the show-context form first for episodes that came from a show, and
skipping the refused call: the refusal costs the 5 s wait for librespot. Do that only
if the live check below shows the context form works; for tracks the refused call
returns at once, so check where the 5 s goes for episodes before changing the order.

## Tests (failing first)

Beside `spotify/playback_track_fallback_tests.rs`:

1. Episode play answers 403 "Restriction violated"; a second `PUT /v1/me/player/play`
   carries the show as `context_uri` and the episode as `offset.uri`; when that
   answers 204 and librespot reports playing, the turn succeeds.
2. An episode with no show URI in hand gets no retry and fails as today.
3. A 403 that is not the benign restriction is not retried.
4. The retry also failing gives one spoken error, not two.

Spec: a scenario in `spotify-playback` next to the track fallback one.

## After deploy (human or a deploy window, Pi)

`play_spotify` for "hard fork" through `/mcp/tools`: the log shows the retry and
`event=playing`, and the latest episode is heard. Stop it afterwards.

## Comments
