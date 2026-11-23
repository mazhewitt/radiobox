# The wake-word pause for Spotify is not aimed at the Radiobox device

Status: needs-triage (2026-11-23 — the fix costs a choice about the wake path; see "Decision needed")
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
