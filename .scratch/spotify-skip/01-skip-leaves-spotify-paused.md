# "Skip song" moves Spotify to the next track and leaves it paused

Status: code landed 2026-11-29, deployed to the Pi 2026-11-30; the spoken check ("Hey Jarvis, skip song" while Spotify plays) is still owed
Priority: high (no Spotify skip is known to have worked in 90 days of logs)
Reported: 2026-11-29
Reporter: mazda ("issues with … skipping tracks"); evidence pull and write-up by claude
Related: `02-skip-phrasings-fall-to-the-llm.md`, spec `openspec/specs/audio-duck-on-wake` (the transitions to `Playing`), spec `openspec/specs/spotify-playback`

## What happened (Pi, times UTC)

| Time | Heard | What the log shows |
|---|---|---|
| 2026-11-26 11:02:56 | "hey jarvis, skip song." | wake pauses Spotify (`librespot player event event=paused`); `playback_control provider branch action="next" provider=Spotify`; a second `paused` 1.1 s later; no `playing`. The next request, 36 s later, was a new play. |
| 2026-11-26 13:38:10 | "hey jarvis, skip song." | same: `paused`, `next`, `paused`, no `playing`. Nine seconds later "jarvis, keep playing" resumed it by hand. |

Two more skips (2026-09-24 "skip 7 songs ahead", 2026-11-03 "skip some") took the same
code path before librespot events were logged, so they very probably ended the same way.
Over 2026-09-01 to 2026-11-29 there are 9 skip-style turns; none is followed by a
`playing` event.

## Cause

The wake pauses Spotify for the capture. Spotify's `next` on a paused device loads the
next track and stays paused. Nothing then resumes it:

- `skills/playback_control/skip.rs:30-35` calls `note_provider_playing` after a
  successful skip. Its comment (lines 48-51) says this "makes end_listen route the
  resume correctly".
- `note_provider_playing` (`conversation.rs:803-811`) sets the intent to `Playing`,
  overwriting `ListenDucked`.
- `end_listen_inner` (`conversation.rs:909-913`) returns early unless the intent is
  still `ListenDucked`. So no resume is sent.

That overwrite is right for a play request, where the play call itself starts audio. It
is wrong for `next` and `previous`, which do not.

The skip is silent by design ("the new track starting IS the confirmation"), so the
household hears the acknowledgement and then nothing.

## Fix

After a successful Spotify `next` or `previous`, resume Spotify, the way a voice seek
does. `note_seek_playing` plus `seek_resume::resume_after_seek`
(`skills/playback_control/seek_resume.rs`) is the pattern: it is gated on the turn's
epoch, so a skip that a newer wake has superseded does not resume over that wake's
capture.

- A skip said after "stop" (intent `UserStopped`, nothing paused by the wake) also
  starts playing. The existing comment already says "skip implicitly resumes"; keep it.
- A skip on the BBC is unchanged ("there's nothing to skip on the radio", then the
  normal end-of-listen resume).
- Correct the comment in `skip.rs` that describes a resume which does not happen.

## Tests (failing first)

`spotify_next_success_returns_silent_envelope` checks only the reply envelope, which is
how this got through. Add, next to it:

1. Wake pauses Spotify (intent `ListenDucked`, `paused.spotify = true`); `next`
   succeeds; by the end of the listen window exactly one `PUT /v1/me/player/play`
   (resume) has reached the Spotify mock, after the `POST /v1/me/player/next`.
2. The same for `previous`.
3. Superseded turn: a newer wake begins before the skip returns; no resume is sent by
   the old turn.
4. Intent `UserStopped`, `next` succeeds: a resume is sent and the intent is `Playing`.

Spec: add a scenario to `spotify-playback` ("a skip resumes playback that the wake
paused") and add `next` / `previous` to the list of transitions in
`audio-duck-on-wake` (spec.md:143). Link the new tests.

## After deploy (human, Pi)

With Spotify playing, say "skip song": the next track is heard within about two
seconds, and the log shows `next` followed by `event=playing`.

## Comments

### 2026-11-29 (scratch-loop, opus-implementer + adversarial-critic)

A voice skip on Spotify now resumes playback. In `skip.rs` the SpotifyOk arm called `note_provider_playing`, which overwrote `ListenDucked`, so the end of the listen window sent no resume. It now calls `seek_resume::resume_after_seek(ctx, Provider::Spotify)`, which records Playing only while the turn's epoch is current and then sends `PUT /v1/me/player/play`. Result: one resume after a skip following a wake pause, playback starting after "stop" (UserStopped), and no resume when a newer wake superseded the turn. The false comment is gone. BBC refusal arm and MCP path unchanged.

Four tests written first in new `skip_resume_tests.rs` (failed for the expected reason): next after wake pause resumes once; previous likewise; a skip superseded by a barge-in wake sends no resume; next after stop starts playback. Harness helpers in `seek_resume_tests.rs` made `pub(super)`.

Spec delta in `openspec/changes/spotify-skip-resumes-playback/` (validates): ADDED spotify-playback requirement (3 scenarios), MODIFIED audio-duck-on-wake. New tests carry `// spec-pending (link on archive ...)` comments; on archive convert to `// spec:` tags and run `spec_trace.py apply`. Mutation test: 4 mutations, all red. `make test-local` exit 0. `make test-all` (Fusion VM leg) not run. Task 1.3 (Pi check after deploy) left open.

**2026-11-30 (claude): deployed; the tool check was not conclusive.** Deployed at
`c00de78f`. I played an artist through `/mcp/tools` and sent `next` and `previous`, but
someone in the house said "Hey Jarvis, stop" at 06:41:15Z, one second after the play
started (my Hard Fork check had just come out of the speaker). Both skips therefore ran
on a stopped player and logged only `event=paused`, which is right after a stop and says
nothing about the fix. I did not repeat it with people in the room. The tools endpoint
also has no wake pause, so it cannot show the failing case anyway. The real check is
spoken: with Spotify playing, "Hey Jarvis, skip song"; the log should show `paused`
(wake), the skip, then `playing`.
