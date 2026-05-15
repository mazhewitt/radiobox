# Spotify deferred follow-ups (post-S4 ship)

Status: ready-for-agent
Reported: 2026-05-15
Reporter: mazda (captured at the close of `openspec/changes/add-spotify-playback`)

## What

The S4 Spotify ship covered album + playlist playback, provider-aware `playback_control` / `now_playing`, and the librespot Quadlet. A handful of items were explicitly out-of-scope and are now tracked here so they don't get lost. Each is a candidate proposal in its own right; none are blocking.

## Deferred items

### Single-track playback

Today's `play_spotify` heuristic returns `Pick(SearchResult)` only for `Artist | Album | Playlist`. Tracks (`type=track` on the Spotify search API) are excluded — the kitchen use case is "play X" meaning "put X on", not "play this one song". If a family member asks for a single track by name ("play Loaded by Primal Scream"), we'd want to:

1. Extend `SearchOutcome` to carry a track context (URI shape: `spotify:track:<id>`, played via `uris=[...]` rather than `context_uri`).
2. Decide the disambiguation rule between "play <track>" and "play <artist's most popular>" — possibly a fast-path regex for "play <X> by <Y>" that goes track-first, with the existing artist-exact-name heuristic remaining default for bare names.

### Skip / next / previous

`playback_control` currently handles `pause | resume | stop`. Spotify offers `POST /v1/me/player/next` and `POST /v1/me/player/previous`. The voice surface needs corresponding regex claims (`next track`, `skip`, `previous`) and provider branching. BBC doesn't have a skip semantic, so this is Spotify-only and needs an error envelope ("there's nothing to skip on the radio") for the BBC branch.

### Volume control

Spotify exposes `PUT /v1/me/player/volume?volume_percent=`. Today volume is host-side (ALSA mixer on the kitchen sink). The split is awkward: voice "turn it down" should adjust the actual loudness, which on a Connect device is the Spotify-controlled volume, not the host mixer. Decide whether volume becomes provider-aware too, or stays host-side and we accept a small Spotify-volume / host-volume divergence.

### Cross-provider queue / "play next"

Out of scope for the foreseeable future. The household doesn't queue.

## Why this isn't urgent

The S4 ship landed the audible-music goal end-to-end. Family usage will reveal which of these is the next bottleneck — better to wait for a real request than to guess.

## Pointers

- `crates/radiobox-orchestrator/src/spotify/mod.rs` — `SearchOutcome`, `SpotifyClient` methods to extend.
- `crates/radiobox-orchestrator/src/skills/playback_control.rs` — provider branching pattern to mirror for skip/volume.
- `openspec/changes/add-spotify-playback/` — the S4 design + tasks; "Did not ship" section of `design/ROADMAP.md#slice-s4` lists these explicitly.
