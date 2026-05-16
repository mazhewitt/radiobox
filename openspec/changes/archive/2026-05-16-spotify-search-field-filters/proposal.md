## Why

The current Spotify search asks the API for `type=artist,album,playlist` with a single freeform `query` blob, then applies a fixed heuristic (artist exact-match → Spotify-owned playlist → top album → fallback playlist). This works for bare queries like "blur" but mis-routes when the user signals structure with "by":

- "play running up that hill by placebo" → the heuristic stops at the Placebo artist exact-match, plays the artist's top tracks instead of the requested song.
- "play release radar" → Spotify has an artist literally named "Release Radar" that ranks above the official playlist, so the heuristic picks the wrong thing.
- "play some jazz from the 60s" → genre and year intent is discarded entirely.

Spotify's Web API supports field filters (`track:`, `album:`, `artist:`, `genre:`, `year:`) and per-request `type=` selection that solve all three cases — but only if we parse the utterance into structured fields before calling search. Phase 3 is also when we'd lift the "no single-track playback" restriction from the original `spotify-playback` slice.

## What Changes

- Extend the `play_spotify` tool schema from `(query, heard_text)` to `(track?, album?, artist?, playlist?, genre?, year?, query?, heard_text)`. `query` becomes the freeform fallback when the LLM can't extract structured fields; the typed fields are preferred.
- Update the scoped Spotify system prompt to instruct the LLM to extract `track`/`album`/`artist`/`playlist`/`genre`/`year` from utterances, with "X by Y" handled as `{track|album: X, artist: Y}` based on lexical cues.
- Build the Spotify search URL from the structured fields: emit field-filtered `q=` and set `type=` to match the dominant field (`track:` → `type=track`, `album:` → `type=album`, etc.).
- Add `track` to the `ContextKind` enum and to `play_context` so single-track URIs (`spotify:track:<id>`) can be played. **BREAKING** the original `spotify-playback` slice's explicit "no track playback" restriction.
- Rewrite the search-outcome heuristic to prioritise: explicit-field exact match → top result of the requested type → current fallback chain (artist-exact, Spotify-owned playlist, top album, fallback playlist).
- Drop the regex fast-path's "play X on spotify" carve-out — the structured LLM call is now the only path, since extracting fields is the new value. (Re-add a fast-path later if latency demands it.)
- Falls back to the current heuristic when no fields are extracted (degrades gracefully on parsing failures).

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `spotify-playback`: search is no longer restricted to album+playlist types; the `play_spotify` tool accepts structured fields, the orchestrator builds field-filtered queries, and single-track URIs are valid playback contexts.

(The `skill-routing` spec is unaffected — it references `play_spotify` only by name; the schema change is internal to the orchestrator and doesn't alter claim/routing behaviour.)

## Impact

- **Affected code**:
  - `crates/radiobox-orchestrator/src/spotify/mod.rs` — `SpotifyClient::search` signature changes to accept structured fields; URL builder updated; `ContextKind::Track` added; `resolve_outcome` rewritten.
  - `crates/radiobox-orchestrator/src/skills/spotify.rs` — `SPOTIFY_SCOPED_SYSTEM_PROMPT` rewritten; `play_spotify_handler` reads new fields; fast-path regex removed.
  - `crates/radiobox-common/src/skill_prompts.rs` — `play_spotify_schema` extended with new optional fields.
- **Deployment target**: Phase 3 orchestrator container on the UTM dev VM and Pi (no new processes or sidecars).
- **Tier**: Tier 2 (Spotify Web API + scoped LLM call to local Ollama); no Tier 3 (browser) work.
- **Risk**: LLM field-extraction reliability — if gemma4:e4b regularly mis-parses, we lose precision vs. the simpler `query` blob. Mitigated by the fallback path: empty fields → current heuristic, so worst case is parity with today.
