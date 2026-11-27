# "Play <song> by <artist> on Spotify" finds the song, plays nothing, and reports success

Status: done (both defects fixed and deployed to the Pi 2026-11-27, orchestrator `eaa5acd`; the live test passed: the track play was refused, retried as its album with the track as the offset, and played — see the last comment) — was: ready-for-human (false success fixed on main 2026-11-24; live test owed) — was: ready-for-human (the false success is fixed in the working copy, not deployed; making the track actually play needs one live test on the Pi — see "Still open")
Reported: 2026-11-24
Reporter: mazda ("I had a lot of issues with Spotify search yesterday")
Related: `.scratch/librespot-connect-session-drift/02-autoresume-ok-but-silent.md` (same 403-taken-as-success mistake, on the auto-resume path), spec `openspec/specs/spotify-playback` ("Spotify Connect device is addressed by name on every play")

## What happened (Pi, 2026-11-23, times UTC)

| Time | Heard | Outcome |
|---|---|---|
| 18:50:19 | "play generals and majors by xtc on spotify" | search right (`Generals And Majors - 2001 Remaster`, `spotify:track:3jJm28Q9MEhnRbxk2LdfkK`); play answered 403; **silence**, turn logged `ok` (turn `bca98a6e`) |
| 18:50:55 | same again | identical (turn `be47efe5`) |
| 18:54:00 | "play xtc on spotify" | artist context, played normally 2 s later |

The search was correct both times. The play step failed:

```
librespot  WARN  couldn't load context info because: context is not available. type: Default
librespot  ERROR librespot_connect::spirc] Client specified an invalid argument { Response status code: 400 Bad Request }
librespot  ERROR librespot_connect::spirc] failed to handle request: Invalid state { context is not available. type: Default }
orchestr.  WARN  spotify: play returned 403 Restriction violated — benign (playback proceeds on device), treating as success
```

No `Loading <…>` line and no `playing` event followed either attempt.

## Two defects

1. **The orchestrator reported success for a play that never started.** `play_context`
   treated every 403 "Restriction violated" on `PUT /v1/me/player/play` as success. That
   rule came from the reclaim-restart race (2026-06-13), where playback does start. Over
   90 days the play step returned this 403 four times: 09-20 and 09-21 (a track loaded
   within a second — genuinely benign) and the two on 11-23 (nothing loaded).
2. **librespot 0.8.0 could not start a single-track (`uris: [track]`) play.** Its own
   request to Spotify got a 400. Not explained. What differs from the one earlier
   single-track play that worked (10-10 14:32, same librespot build): on 10-10 the
   transfer restored a previous session first; on 11-23 librespot had had no Connect
   session since `SESSION_DELETED` on 11-20 17:15. A context play (artist) on the same
   session-less device worked three minutes later. Two failures and one success is not
   enough to call it; a Spotify-side change since 10-10 is equally possible. No matching
   upstream librespot report was found.

## Fixed (working copy, 2026-11-24)

Defect 1. A 403 "Restriction violated" on the play step now counts as started only
once librespot reports `playing` at or after the start of that play, within the
confirmation window (`autoresume_confirm_timeout_ms`, 5 s). Otherwise the play is a
rejected play: spoken "Sorry, Spotify isn't reachable right now.", `spotify_play_failed`
on the MCP surface, device not remembered, provider not switched.

- code: `crates/radiobox-orchestrator/src/spotify/playback.rs` (`play_context`,
  `playing_confirmed_since`), timeout wired in `server.rs`
- spec: two scenarios, "A refused play that starts anyway is a success" and
  "A refused play that never starts is a failure"
- tests: `play_context_403_restriction_on_play_*` (unit, in `spotify/playback_tests.rs` —
  the inline test module moved out of `playback.rs`, which the change had pushed over
  the file-size tripwire; the file left the size baseline, 20 → 19),
  `play_spotify_play_403_with_no_playback_returns_502_spotify_play_failed` (MCP). Against
  the old behaviour the MCP test returns `200 … "state":"playing"`, which is 11-23 exactly.

Needs a Pi deploy to take effect.

## Still open

Defect 2: the track still will not play; it now says so. Deciding the fix needs a live
test on the Pi (it makes sound, so in a window):

1. With librespot idle and session-less, `POST /mcp/tools/play_spotify`
   `{"track":"generals and majors","artist":"xtc"}`. Does it still fail? If it plays,
   the cause was session state or a passing Spotify fault.
2. If it fails: play the same track as `context_uri: <its album>` +
   `offset: {uri: <track>}` (curl against the Web API with the orchestrator's token).
   If that plays, single tracks should be sent that way — at least as the fallback
   when the `uris` play is refused. Cost: the album carries on after the track, where
   a `uris` play stops or autoplays.
3. If neither plays, capture librespot at `--verbose` for the 400's request URL.

The spoken error for this case was the generic "Spotify isn't reachable". Reworded
2026-11-24, see Comments.

## Comments

- 2026-11-24 (Maz, grilling session): decided.
  - **The confirmation window stays 5 s**, shared with the auto-resume. The path fired
    four times in 90 days, and saying "failed" and then starting the music is the worse
    mistake.
  - **The spoken error is reworded now**, not once the cause is known: a request Spotify
    answered and refused says "Sorry, Spotify wouldn't play that." The unreachable
    wording stays for requests Spotify did not answer, or answered with a 5xx. Done the
    same day: `skills/spotify/failure.rs` (`SPOTIFY_PLAY_REFUSED`), the spec scenario
    "A refused play that never starts is a failure", and
    `refused_play_that_never_starts_says_spotify_would_not_play_it`
    (`skills/spotify_bare_play_tests.rs`, red against the old text).
  - **If the live test shows the album route works** (step 2 under "Still open"): send a
    single track as album context plus offset **only as the fallback after a refused
    `uris` play**, not always. Two failures and one success do not justify changing the
    normal path, and the fallback keeps today's behaviour after the song ends. The cost
    is accepted: the 5 s confirmation wait runs before the retry.
  - **The live test runs in the Pi window of Wednesday 2026-11-25 evening**, straight
    after the deploy and `verify-pi`.

- 2026-11-26 (claude): deployed and tested live. Maz opened the window ("no one home").
  `make update-pi` from a clean workspace at `6a73ef39` (orchestrator image `9ae2962`),
  exit 0; `make verify-pi` 90 ok, 0 failed. Times UTC.

  | Time | Request (`POST /mcp/tools/play_spotify`) | Result |
  |---|---|---|
  | 09:12:42 | `{"track":"generals and majors","artist":"xtc"}`, librespot idle and session-less | search right; play 403; librespot `400 Bad Request` / `context is not available`; **502 `spotify_play_failed`** after 22 s (10 s librespot reconnect, 5 s confirmation) |
  | 09:13:42 | the same, librespot now holding a session (the transfer had restored the last one, paused) | identical failure, 8.6 s |
  | 09:14:22 | `{"album":"black sea","artist":"xtc"}` (the track's album, as a context) | **playing** in 0.6 s; paused by hand at 09:14:34 |

  What this settles:
  - **Defect 1 is fixed in prod.** A refused play that never starts is reported as a
    failure, with the new log line "play returned 403 Restriction violated and librespot
    never reported playing".
  - **Defect 2 is not session state and not a passing fault.** The `uris: [track]` play
    has now failed four times out of four since 11-23, with and without a session.
    Context plays work. So something changed on Spotify's side after the one success of
    10-10, for this librespot build (0.8.0, image `bookworm-2026-03-14`).
  - **Step 2 could not be run by curl.** The Pi's token file holds only the refresh
    token, and refreshing it outside the orchestrator risks the rotating-token
    revocation of `spotify-token-revocation-rootcause`. What was run instead is the
    album as a plain context (third row). The `offset` half is untested.

  Next, built the same day as the decision of 2026-11-24 says (fallback only): when a
  track play (`uris`) is answered 403 "Restriction violated" and the search result
  carried the track's album, the orchestrator plays the album as the context with
  `offset: {uri: <track>}`. Difference from the decision as recorded (claude's call):
  the retry is sent at once, not after the 5 s confirmation wait, and the confirmation
  rule is applied to the retry's answer. Reason: the `uris` play now fails every time,
  so waiting first would put about 5 s of silence before every single song. If the
  first play had in fact started (the harmless 403 of 09-20 and 09-21), the retry
  restarts the same track within a second.
  Open for Maz: with four failures in four, the album route could be the first choice
  for tracks, not the fallback. That saves one refused request per song and nothing
  else, so it is left as decided.

- 2026-11-27 (claude, deploy window given by Maz): **the album fallback works in prod.**
  Pi on orchestrator `eaa5acd` (`make update-pi` exit 0, `make verify-pi` 90 ok, 0
  failed). One live play through `POST :8080/mcp/tools/play_spotify`
  `{"track":"generals and majors","artist":"xtc"}`, times UTC:

  | Time | Log line |
  |---|---|
  | 19:50:51.005 | search picked `spotify:track:3jJm28Q9MEhnRbxk2LdfkK` |
  | 19:50:51.352 | `track play returned 403 Restriction violated — retrying at once as its album with the track as the offset`, album `spotify:album:6sLuXZdrb1cmsAnfrmgbrU` |
  | 19:50:51.446 | `track play fallback to album context started` |
  | 19:50:52.821 | librespot `playing` |
  | 19:50:57.714 | librespot `paused` (the test's own pause) |

  The tool answered 200 in 0.95 s with `state: playing`, `context_type: track` and the
  track's name. That is five refusals of the `uris` play in five since 11-23, and the
  first proof of the `offset` half.
  Left as decided: the album route stays the fallback, sent at once. Not covered: a
  bare "play" of a remembered track (the album is not stored).
