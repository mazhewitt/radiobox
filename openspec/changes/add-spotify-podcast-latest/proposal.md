# Change: add-spotify-podcast-latest

> Created: 2026-05-31
> Status: draft

## Why

`add-spotify-podcasts` shipped Connect-resume semantics: "play the podcast Hard Fork" dispatches `{"context_uri": "spotify:show:<id>"}` and lets Spotify Connect pick the episode. On UTM verification with a kitchen account that had never played the show, Connect resumed the oldest / intro episode ("What's a Hard Fork?", 2022) rather than the most-recent one. Episodic content is consumed forward — the user's intent on "play the podcast X" is almost always "the latest episode". See `.scratch/spotify-podcast-latest-episode/`.

## What Changes

- Default "play the podcast X" to the **most-recent episode**: after a show resolves to `spotify:show:<id>`, fetch episode position 0 (`GET /v1/shows/{id}/episodes?limit=1`) and play that single episode (`{"uris": ["spotify:episode:<id>"]}`) instead of the show context.
- Gracefully fall back to the show `context_uri` (the old resume behaviour) when the episode lookup fails or returns no episodes, so the play still starts.
- Strip recency filler ("latest"/"newest"/"the") from the `show` field so "play the latest hard fork" → `show="hard fork"` (otherwise it leaks `show="latest hard fork"` and mis-matches "Hard Fork AI").
- Add `ContextKind::Episode` so the play dispatcher uses the `uris=[...]` body for episode URIs (same shape as a single track).
- Refactor the duplicated `play_spotify_handler` / `dispatch_play_spotify` resolve→play bodies into one shared helper so the new show→episode branch is written once, not twice.
- Not breaking: no deployed consumers depend on resume semantics; per project convention we migrate tests and cut cleanly rather than carry a shim.

## Capabilities

### Modified Capabilities
- `spotify-playback`: removes the "show context URI for Connect-side resume" requirement and replaces it with a "latest episode (fallback to show context)" requirement; updates the podcast scenarios on the main voice-playback requirement to dispatch the latest episode; adds show-field recency-filler stripping.

## Impact

- Affected specs: `spotify-playback`
- Affected code:
  - `crates/radiobox-orchestrator/src/spotify/types.rs` (`ContextKind::Episode`)
  - `crates/radiobox-orchestrator/src/spotify/playback.rs` (episode body shape)
  - `crates/radiobox-orchestrator/src/spotify/episodes.rs` (new — `latest_episode`)
  - `crates/radiobox-orchestrator/src/skills/spotify.rs` (show→episode policy; dedup of the two handlers)
  - `crates/radiobox-common/src/skill_prompts.rs` (show filler-stripping rule)
- Development phase: Phase 3 (on-VM containers); deployment targets Pi + UTM mirror. No content-tier or VPN change (Spotify is not geo-gated).
