## 1. Prompt updates (mac-studio)

- [x] 1.1 Extend `SPOTIFY_SCOPED_SYSTEM_PROMPT` in `crates/radiobox-orchestrator/src/skills/spotify.rs` with the explicit-marker rule: `the track <X>` / `<X> track` → set `track`; `the album <X>` / `<X> album` → set `album`; `the playlist <X>` / `<X> playlist` → set `playlist`. Marker noun stripped from field value. `by <Y>` clause sets `artist`. Rule precedes the existing "X by Y" tiebreaker.
- [x] 1.2 Mirror the same explicit-marker rule into `SPOTIFY_PROMPT_FRAGMENT` in `crates/radiobox-common/src/skill_prompts.rs` (the aggregator union path).
- [x] 1.3 Update the `track`, `album`, and `playlist` field descriptions in `play_spotify_schema()` (same file) with one example each that demonstrates the explicit-marker form (e.g. `track`: "'play the track Wet Dream by Wet Leg' → track='Wet Dream', artist='Wet Leg'").

## 2. Prompt-shape unit tests (mac-studio)

- [x] 2.1 Add `scoped_prompt_mentions_explicit_marker_rule` to `skills/spotify.rs::tests` — asserts `SPOTIFY_SCOPED_SYSTEM_PROMPT` contains the substrings "the track", "the album", "the playlist" so prompt regressions surface as failing unit tests.
- [x] 2.2 Add an equivalent `prompt_fragment_mentions_explicit_marker_rule` against `SPOTIFY_PROMPT_FRAGMENT` in `crates/radiobox-common/src/skill_prompts.rs` tests (or co-locate in `skills/spotify.rs::tests`).
- [x] 2.3 Extend `extract_structured_query_*` tests with a `extract_structured_query_explicit_track_marker` case asserting `{track="Wet Dream", artist="Wet Leg"}` is the expected `StructuredQuery` when the tool call carries those fields (this is a contract test, not an LLM test).

## 3. Wiremock fixture tests (mac-studio)

- [x] 3.1 In `crates/radiobox-orchestrator/src/spotify/tests.rs`, add `search_explicit_album_marker_picks_top_album` mirroring `search_album_field_picks_top_album` but with `StructuredQuery { album: Some("sam's town"), .. }` and asserting `q=album:%22sam%27s%20town%22 &type=album` lands on `spotify:album:SAMS_TOWN`.
- [x] 3.2 Add `search_explicit_playlist_marker_picks_top_playlist` for `StructuredQuery { playlist: Some("best of the killers"), .. }` — asserts the bare `q=best%20of%20the%20killers&type=playlist` URL and Spotify-owned-preferred outcome.
- [x] 3.3 Add `search_explicit_track_marker_picks_top_track` for `StructuredQuery { track: Some("Wet Dream"), artist: Some("Wet Leg"), .. }` — asserts `q=track:%22Wet%20Dream%22%20artist:%22Wet%20Leg%22&type=track` and `ContextKind::Track`.
- [x] 3.4 Add `play_context_track_uses_uris_body` (or extend the existing `play_context_*` test if present) verifying that `ContextKind::Track` produces `PUT /v1/me/player/play` with body `{"uris": ["spotify:track:..."]}`, distinct from the `context_uri` shape used for album/playlist/artist.

## 4. Claim-regex no-`spotify`-keyword coverage (mac-studio)

- [x] 4.1 Confirm the existing `claim_matches_representative_utterances` in `skills/spotify.rs::tests` already covers `play the track <X> by <Y>` (the `track` keyword alone). If not, add the four family phrasings ("Hey jarvis play the Sam's Town Album on Spotify", "play Mr Brightside by the Killers on Spotify", "play the 'best of the Killers' playlist on Spotify", "play the track Wet Dream by Wet Leg") to the `yes` list.
- [x] 4.2 Add a negative regression to `claim_does_not_match_non_spotify_utterances` asserting "play The Track" (a hypothetical BBC programme title) — if today's regex would mis-claim, that's expected behaviour for now and noted in the test comment; otherwise add the assertion.

## 5. Scratch + spec housekeeping

- [x] 5.1 Run `openspec validate spotify-explicit-type-markers --strict` and ensure it passes.
- [x] 5.2 Run the full test suite locally: `cargo test -p radiobox-orchestrator -p radiobox-common spotify`. Confirm new tests pass and nothing in the existing suite regresses.
- [x] 5.3 Run `make test-local` to exercise the orchestrator's broader unit/integration suite.
- [x] 5.4 Edit `.scratch/spotify-deferred-followups/README.md` — mark the "Single-track playback" section as "superseded by `spotify-explicit-type-markers` 2026-05-19" (or delete the section entirely; the rest of the file stays).
- [x] 5.5 Manual smoke on UTM: `make deploy-utm`, then speak each of the four family phrasings into the UTM mic. Confirm each produces the expected ContextKind + audible playback. (Requires UK VPN per `feedback_bbc_calls_via_gluetun` to be on — but Spotify is non-geo-gated, so VPN is incidental here.)
- [x] 5.6 Manual smoke on kitchen Pi: `make deploy-pi`, then speak the four phrasings. Confirm parity with UTM.
