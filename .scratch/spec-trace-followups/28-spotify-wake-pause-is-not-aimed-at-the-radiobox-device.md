# The wake-word pause for Spotify is not aimed at the Radiobox device

Status: code landed 2026-11-23, Pi deploy outstanding — was: needs-triage (2026-11-23 — the fix costs a choice about the wake path; see "Decision needed")
Priority: low
Reported: 2026-11-23
Reporter: claude (test-gap lanes run 2, unit B062; an honest test of the scenario was red on unchanged code)

## Symptom

Not seen in use. It would look like this: someone plays Spotify on the
Radiobox, then moves the session to their phone or another speaker from the
Spotify app. The Radiobox still believes Spotify is its provider. The next
"hey Jarvis" in the kitchen pauses the music on the other device.

## Cause

`/listening/start` pauses through the Web API whenever
`current_provider == Spotify`
(`crates/radiobox-orchestrator/src/http/listening.rs:110-112`).
`SpotifyClient::pause` (`crates/radiobox-orchestrator/src/spotify/playback.rs:150`)
sends a bare `PUT /v1/me/player/pause` with no `device_id`, so Spotify pauses
whichever device is active on the account.

## What the spec says

`audio-duck-on-wake/wake-detection-while-spotify-is-playing-pauses-via-the-spotify-web-api`:
the orchestrator calls `PUT /v1/me/player/pause` "on the named "Radiobox"
Spotify Connect device". Every other clause of the scenario holds.

## Decision needed

`next`, `previous` and `seek` already aim at the device: they call
`resolve_device_id()` (`playback.rs:342`), which looks the device up by name
with a Web API call. Doing the same on the wake path adds a round trip before
the capture opens. The options:

1. Look the device up on every wake. Simple; slower wake when Spotify is the
   provider.
2. Remember the device id from the last successful `play_spotify` and send it
   with the pause. No extra round trip; a stale id makes the pause fail, which
   the wake path already tolerates (it logs and opens the capture).
3. Change the spec to "the active Spotify session" and accept the symptom.

Claude's lean: option 2.

## Test surface

`crates/radiobox-orchestrator/tests/` wake tests with the Spotify Web API
double (the existing `audio_duck_on_wake*` files): assert the pause request
carries `device_id=<the Radiobox device>`. The scenario is in
`.scratch/spec-traceability/SET-ASIDE.tsv`; remove its line when the test is
linked.

## Comments

**2026-11-23, decision.** Maz: "go with option 2 on 28".

**2026-11-23, done (claude).** `SpotifyClient` remembers the device id each
successful `play_context` started playback on (`played_device_id`), and
`/listening/start` pauses through the new `pause_played_device()`, which
sends `PUT /v1/me/player/pause?device_id=<id>`. Test first:
`crates/radiobox-orchestrator/tests/audio_duck_on_wake_spotify_device.rs`
(red on the old code; five mutants caught). The scenario is linked and off
`SET-ASIDE.tsv`.

What the fix does not cover, by choice:

- **No id remembered** (Spotify started from the app, or the orchestrator
  restarted since the last play): the pause stays bare. `current_provider`
  is Spotify there only because librespot reported itself playing, so the
  Radiobox is the active device. Pinned by a second test in the same file.
- **Voice "pause" and "stop"** still send the bare pause
  (`playback_ops/pause_resume.rs:40`), although `playback/spec.md:114` also
  says "on the named "Radiobox" device". Aiming them would change what
  someone hears: today "Jarvis, stop" stops a session that has moved to a
  phone; aimed, it would fail and speak an error. Not decided; left as is.
- **The resume at the end of the turn** is still the bare
  `PUT /v1/me/player/play`. It cannot carry the device id: with one, Spotify
  would start playback on the Radiobox and pull the session back from the
  phone.

Not checked against the real Spotify API: what it answers to a pause naming a
device that exists but is not the active one. Any error gives `paused: false`
and the capture opens, which is the wanted outcome; only the log line
("capture proceeds with music at full volume") is then misleading.

**2026-11-24, decision on voice "pause" and "stop" (Maz).** Asked what
"Jarvis, stop" should do when the music has moved to a phone: "Keep it: stop
the phone". The code stays as it is; `playback/spec.md` now says pause and
stop carry no device id and act on the account's active session, and
`pause_stop_resume_spotify_mcp_tests.rs` asserts that no device id is sent
even after a play on the Radiobox (red when the pause is aimed).

