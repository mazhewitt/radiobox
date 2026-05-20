# Spotify deferred follow-ups (post-S4 ship)

Status: partially-resolved (skip + volume landed in `playback-control-skip-volume` 2026-05-17)
Reported: 2026-05-15
Reporter: mazda (captured at the close of `openspec/changes/add-spotify-playback`)

## What

The S4 Spotify ship covered album + playlist playback, provider-aware `playback_control` / `now_playing`, and the librespot Quadlet. A handful of items were explicitly out-of-scope and are now tracked here so they don't get lost. Each is a candidate proposal in its own right; none are blocking.

## Resolved (2026-05-17)

- **Skip / next / previous** — landed via `playback-control-skip-volume`. `playback_control` extended with `next`/`previous` actions; Spotify → Web API skip; BBC → graceful refusal "there's nothing to skip on the radio".
- **Volume control** — landed in same change. Provider-aware: Spotify → Web API volume R-M-W (per-provider mutex); BBC → resolver `POST /volume/host` → host ALSA `amixer`. Also landed `restart` (Spotify seek-to-0; BBC on-demand seek-to-0; BBC live schedule-aware rewind via the RMS API).

## Still deferred

### Single-track playback — superseded by `spotify-explicit-type-markers` 2026-05-19

The `SearchOutcome` track extension landed as part of the structured-fields refactor (`ContextKind::Track` with `uris=[...]` body shape). The remaining disambiguation rule — "play `<X>` by `<Y>`" routing and explicit-marker phrasings ("the track X", "the album X", "the playlist X") — is pinned by `openspec/changes/spotify-explicit-type-markers/` and its fixture-test coverage of the four family phrasings.

### Cross-provider queue / "play next"

Out of scope for the foreseeable future. The household doesn't queue.

## Why this isn't urgent

The S4 ship landed the audible-music goal end-to-end. Family usage will reveal which of these is the next bottleneck — better to wait for a real request than to guess.

## Pointers

- `crates/radiobox-orchestrator/src/spotify/mod.rs` — `SearchOutcome`, `SpotifyClient` methods to extend.
- `crates/radiobox-orchestrator/src/skills/playback_control.rs` — provider branching pattern to mirror for skip/volume.
- `openspec/changes/add-spotify-playback/` — the S4 design + tasks; "Did not ship" section of `design/ROADMAP.md#slice-s4` lists these explicitly.
