## Why

Since 2026-11-23 librespot refuses single-item `uris` plays with 403 "Restriction violated" while context plays still start. Tracks got an album-context retry (`.scratch/spotify-track-play-refused-silent/01`); podcast episodes, also played as `uris`, still fail silently (`.scratch/spotify-track-play-refused-silent/02`).

## What Changes

- An episode resolved from a show carries its show URI.
- When the episode's `uris` play is answered 403 "Restriction violated", the orchestrator retries once, at once, as `{ "context_uri": "<show>", "offset": { "uri": "<episode>" } }`, judged like any play. Same on the regex-claim and aggregator paths.
- Sending the show context first is NOT part of this change; it waits on the Pi live check.

## Capabilities

### Modified Capabilities
- `spotify-playback`: the refused-single-item retry covers episodes as well as tracks; the podcast requirement's "episode is dispatched as `uris`, not `context_uri`" rule names this retry as its one exception.

## Impact

`crates/radiobox-orchestrator/src/spotify/{playback,types,episodes}.rs`, `skills/spotify/episodes.rs`. `SearchResult::album_uri` renamed `fallback_context_uri`; `play_with_album_fallback` renamed `play_with_context_fallback`. Spotify Web API only; no resolver contract change.
