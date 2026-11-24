# A turn that a newer wake superseded still ends the newer listen window and resumes playback under it

Status: ready-for-human (fixed and on main 2026-11-24, not deployed; ships in the Pi window of Wednesday 2026-11-25 evening, then close) — was: ready-for-human (fixed in the working copy 2026-11-24, not deployed)
Reported: 2026-11-24
Reporter: mazda (via the 2026-11-23 Spotify session; see `.scratch/spotify-track-play-refused-silent/01-track-play-refused-nothing-plays.md`)
Related: spec `openspec/specs/audio-duck-on-wake` (listen-window token), `02-stop-everything-leaves-spotify-playing.md`

## What happened (Pi, 2026-11-23, times UTC)

| Time | Event |
|---|---|
| 18:54:11.8 | wake 1, Spotify (XTC) paused for the capture |
| 18:54:13.8 | turn `6a19c94a` heard "fold him up" (said: "volume up"), no route, starts the ~10 s teaching reply |
| 18:54:20.5 | wake 2 during that reply — a newer listen window |
| 18:54:21.9 | turn `f6f8b297` heard "play bob" (said: "volume up"), routed to BBC |
| 18:54:23.6 | turn 1's reply ends → `complete(None)` |
| 18:54:23.8 | librespot `playing` — **Spotify resumed while turn 2 was still resolving** |
| 18:54:33.2 | turn 2 starts BBC "Travels with Bob". Spotify is not paused again: both play |
| 18:54:47 | "stop everything" stops the BBC stream only (see 02) |

librespot then played without a break until 18:58:53 (`Loading <Dear God>` at 18:57:59
lands exactly one track length after 18:54:04, less the 11.6 s wake-1 pause).

## Cause

`turn_ending` gave the no-route, ASR-unavailable and empty-transcript endings
`EndListen::Untokened`, and `finalize_listen_error` called `complete(state, None)`.
`end_listen_inner` treats a missing token as "whatever window is current"
(`(Some(_), None) => true`), so an old turn finishing late closed the newer turn's
window and, the intent being `ListenDucked`, issued the resume. The successful-turn
ending already passed its own token; the failing ones, which are the ones that speak
for seconds and so invite a barge-in, did not.

## Fixed (working copy, 2026-11-24)

Those endings now complete under the turn's own token; `EndListen::Untokened` is gone.
A pre-router validation failure still passes `None` (the multipart never parsed, so
the token is unknown).

- code: `http/listen/turn_decision.rs`, `http/listen/endings.rs`, `http/listening.rs`
  (`finalize_listen_error` takes the token), `http/listen/mod.rs`
- spec: scenario "A superseded turn that fails does not end the newer listen window"
- tests: `superseded_turn_that_fails_does_not_end_the_newer_window_or_resume`
  (`tests/audio_duck_on_wake_listen_window.rs`; red before the fix, and red again with
  the error finalizer reverted to `None`); the `turn_ending` table test pins the
  no-route, ASR-unavailable and empty endings to `WithToken`. In that test both failure
  cases end through the error finalizer. The no-route ending, which is the 11-23
  incident itself, has its own end-to-end test since the same day (see Comments). The
  ASR-unavailable-before-routing and empty endings are pinned by the table test only.

## Comments

- 2026-11-24 (Maz, grilling session): decided.
  - **One end-to-end test of the no-route ending before the deploy.** Added:
    `superseded_no_route_turn_does_not_end_the_newer_window_or_resume` (same file). The
    LLM stub answers in prose with no tool call, so the turn ends as `no_speech` through
    the no-route branch. With the no-route `end_listen` put back to `None` this test
    goes red and the older one stays green, so the older test did not cover the path.
  - **The pre-router validation failure keeps `None`** and is accepted: it returns in
    milliseconds, so there is no long reply to barge into.
  - `02` is decided and ready-for-agent.
