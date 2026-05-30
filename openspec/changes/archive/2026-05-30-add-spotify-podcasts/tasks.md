## 1. Search-layer surface (mac-studio)

- [x] 1.1 Add `Show` variant to `ContextKind` in `crates/radiobox-orchestrator/src/spotify/types.rs`
- [x] 1.2 Add `show: Option<String>` field to `StructuredQuery` in `crates/radiobox-orchestrator/src/spotify/search.rs`; update `is_empty()` to include `show`
- [x] 1.3 Extend `build_search_query` in `search.rs` so a non-empty `show` sets `type=show` and emits a freeform `q=<X>` (no `show:` field-filter — Spotify's search syntax does not define one)
- [x] 1.4 Extend `resolve_outcome` in `search.rs` with a `show` branch placed BEFORE the genre/year and playlist branches so `show` short-circuits identically to `track`/`album`; the branch SHALL pick the top show from `parsed.shows.items` and return `SearchOutcome::Pick(SearchResult { kind: ContextKind::Show, ... })`
- [x] 1.5 Add the `shows: Option<SearchPage<RawShow>>` field to `SearchResponse` and a `RawShow { uri, name }` struct in `search.rs`
- [x] 1.6 Add no-fields fallback guard: confirm `resolve_outcome`'s freeform fallback path does NOT include `type=show` — only `type=artist,album,playlist`

## 2. Search-layer tests (mac-studio)

- [x] 2.1 Add a `search_structured` unit test in `search.rs` covering `StructuredQuery { show: Some("hard fork"), .. }` → mock response → `Pick(Show)` assertion
- [x] 2.2 Add a unit test asserting `build_search_query` for `show`-only emits `type=show&q=hard%20fork` (no `show:` field-filter)
- [x] 2.3 Add a unit test asserting the no-fields fallback (`StructuredQuery { query: Some(...), .. }`) does NOT include `type=show` in the issued URL
- [x] 2.4 Add a unit test asserting that when `show` is set alongside `query`, `show` wins (mirrors the `album`/`track` precedence)

## 3. Skill surface — claim regex and LLM extraction (mac-studio)

- [x] 3.1 Update the Spotify claim regex in `crates/radiobox-orchestrator/src/skills/spotify.rs` to `\b(spotify|album|track|artist|playlist|podcast)\b`
- [x] 3.2 Extend the scoped-LLM prompt fragment in `skills/spotify.rs` to document the `show` field and the `podcast` marker noun rule (`the podcast <X>`, `<X> podcast`, `the <X> podcast` → set `show`, strip marker); reuse the wording style of the existing `album`/`track`/`playlist` marker docs
- [x] 3.3 Extend the deterministic post-LLM marker-noun validator (if one exists) to also strip `podcast` from a `show` field value; if no such validator exists, ensure the LLM prompt examples cover the strip behaviour
- [x] 3.4 Update `dispatch_play_spotify` to read the `show` field and pass it into `StructuredQuery`; on a `ContextKind::Show` outcome, build the play body as `{"context_uri": "spotify:show:<id>"}` (same shape as the existing album/playlist/artist context branches)
- [x] 3.5 Confirm the play call site does NOT fetch `/v1/shows/{id}/episodes` and does NOT call any `/v1/me/episodes` endpoint; the dispatch SHALL be `transfer` + `play` with the show context URI, end of path

## 4. Aggregator-path parity (mac-studio)

- [x] 4.1 Update the `play_spotify` tool schema exposed to the aggregator LLM (in `skills/spotify.rs` or wherever `tool_subset` lives) to include the `show` field alongside `track`/`album`/`playlist`
- [x] 4.2 Update the aggregator system-prompt fragment to mention the `podcast` marker rule with one example, matching the existing album/track examples
- [x] 4.3 Confirm `dispatch_play_spotify` on the aggregator path reads `show` and reaches the same `search_structured` → `play_context` code path as the regex-claimed path (no duplicated logic)

## 5. Snapshot fixtures (mac-studio)

- [x] 5.1 Add a level4 fixture `play-the-podcast-hard-fork.snapshot.toml` under `crates/radiobox-orchestrator/tests/fixtures/level4/` covering the regex-claim path with `show = "Hard Fork"`
- [x] 5.2 Add a level4 fixture `play-the-hard-fork-podcast.snapshot.toml` covering the `<X> podcast` shape
- [x] 5.3 Add a level4 fixture `play-pivot-podcast-on-spotify.snapshot.toml` covering combined `podcast` + `on spotify`
- [x] 5.4 Add a level4 fixture `play-pivot-on-spotify.snapshot.toml` asserting the bare form (no marker) does NOT set the `show` field and falls into the music heuristic
- [x] 5.5 Add a level4 fixture covering the BBC-overlap case: `play-the-in-our-time-podcast.snapshot.toml` asserting the marker forces Spotify dispatch (not `play_audio`) even though `b006qykl` exists in `resolver/podcasts.yaml`
- [x] 5.6 Add an aggregator-path fixture exercising the `play_spotify(show = …)` extraction on an ASR-degraded turn

## 6. Claim blast-radius test (mac-studio)

- [x] 6.1 Extend `crates/radiobox-orchestrator/tests/spotify_claim_blast_radius.rs` to assert that `\bpodcast\b` claims (positive cases) and that "show me the weather", "show me the news", and similar imperative `show`/`episode` utterances do NOT claim (negative cases)

## 7. Live Spotify integration test (optional, mac-studio)

- [ ] 7.1 Add a live-integration test (gated behind the existing `RADIOBOX_SPOTIFY_LIVE` env guard) that POSTs `play_spotify(show = "in our time")` against the real Spotify Web API and asserts a 2xx from `/v1/me/player/play` and a `spotify:show:` context URI in the request body; verify Connect-side resume behaviour is observable on the kitchen device

## 8. Spec clarification on podcasts capability (mac-studio)

- [x] 8.1 No code change — capability scope is enforced by the marker-noun rule. Confirm at archive time that `openspec/specs/podcasts/spec.md` carries the BBC-only scope clarification after the change is archived.

## 9. Verification before merge

- [x] 9.1 `cargo test -p radiobox-orchestrator` passes locally
- [x] 9.2 `make test-local` passes
- [x] 9.3 Manual verification on UTM: `make deploy-utm`, then voice-test "play the podcast hard fork" against the dev stack and confirm Spotify Connect picks up the show on the Radiobox device
- [x] 9.4 Manual verification on UTM: voice-test "play in our time" still routes to BBC (`play_audio` tier1 short-circuit) — no regression
- [x] 9.5 Manual verification on UTM: voice-test "show me the weather" still routes to the weather skill (no false Spotify claim from the regex change)

> UTM verification surfaced a separate follow-up — see `.scratch/spotify-podcast-latest-episode/` — where Connect-side resume on a never-played show starts at the intro / first episode rather than the latest. This is the deferred "latest override" semantics explicitly listed in the proposal as out of scope.
