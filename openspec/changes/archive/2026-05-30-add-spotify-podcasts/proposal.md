## Why

The Spotify skill currently covers music (tracks, albums, artists, playlists) but not podcasts, so non-BBC shows the kitchen account follows (Hard Fork, Pivot, The Daily, etc.) cannot be played by voice. The BBC `podcasts` capability covers BBC Sounds programmes but does not give the family resume-where-left-off semantics, which is the natural fit for episodic content the family listens to across devices on the shared kitchen Spotify Premium account.

This is a Phase 3 surface extension on the kitchen Pi deployment — same routing, same Connect device, same auth — adding one new `type=` to the existing search cascade.

## What Changes

- Extend the Spotify claim regex to add `\bpodcast\b` so utterances like "play the podcast Hard Fork" claim the Spotify skill without requiring the word `spotify`.
- Extend the scoped LLM extractor's explicit-marker-noun rule to cover `podcast`: `the podcast <X>` / `<X> podcast` / `the <X> podcast` → set a new structured `show` field, strip the marker noun.
- Add `show: Option<String>` to `StructuredQuery` and a `Show` variant to `ContextKind`.
- Add a `type=show` branch to the search builder: when `show` is set, query Spotify's `/v1/search?type=show&q=<X>` and pick the top result.
- Play the chosen show via `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`. Spotify Connect handles resume on its own — most recent episode on first listen for the kitchen account, exact-position resume thereafter.
- Mirror the marker-noun rule on the aggregator (ASR-degraded) path, matching the existing parity scenario for albums/tracks/playlists.
- Clarify the `podcasts` capability scope: it is BBC-only. The marker word `podcast` is a Spotify routing signal and does NOT touch the BBC tier1/tier3 path, even when the named show happens to also exist in `resolver/podcasts.yaml`.

Out of scope for this slice (deferred):

- Explicit "latest" override ("play the latest Hard Fork on spotify") — would need `/v1/shows/{id}/episodes?limit=1` and play a `spotify:episode:<id>` URI instead of a show context.
- Specific-episode lookup ("episode 47 of <X>", "yesterday's <X>").
- Curated Spotify show catalog (mirror of `resolver/podcasts.yaml`).
- Resume-position read-back via Web API (would require adding the `user-read-playback-position` scope and re-running `make spotify-auth`).
- `show` / `episode` as bare marker nouns. `show` is rejected because it false-matches utterances like "show me the weather"; `episode` is deferred until episode-N lookup is in scope.

## Capabilities

### New Capabilities

None — this slice extends an existing capability.

### Modified Capabilities

- `spotify-playback`: adds podcast surface to the existing skill. Deltas cover the claim regex, the explicit-marker-noun rule, the structured search field set, the search builder, the playback dispatch, and the aggregator-path parity scenario.
- `podcasts`: adds a one-paragraph scope clarification stating this capability is BBC-only and that the `podcast` marker noun in voice utterances routes to the Spotify skill, not this capability.

## Impact

- **Code touched**:
  - `crates/radiobox-orchestrator/src/skills/spotify.rs` — claim regex; LLM extraction prompt/parser; aggregator-path dispatch.
  - `crates/radiobox-orchestrator/src/spotify/search.rs` — `StructuredQuery`, `build_search_query`, `resolve_outcome`, `ContextKind`.
  - `crates/radiobox-orchestrator/src/spotify/playback.rs` — `play_context` call site already accepts a generic `context_uri`; no signature change expected.
- **Spotify Web API**: one new endpoint usage: `GET /v1/search?type=show&q=<X>`. No new scopes; `user-modify-playback-state` already covers `PUT /v1/me/player/play` for show contexts.
- **Auth**: no operator action required. The refresh token on disk continues to work.
- **Deployment**: no Quadlet / Ansible / image-tag changes. Orchestrator container rebuild only.
- **Tests**: new snapshot fixtures under `crates/radiobox-orchestrator/tests/fixtures/level4/` for podcast utterances; new `search_structured` unit tests for `type=show` branch.
- **Risk**: low. Same dispatch shape as music; the only new thing is one search-type branch and one marker-noun extension. Resume semantics rely on Spotify-side behaviour that's already battle-tested in the mobile app.
