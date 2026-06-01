# Tasks: add-spotify-podcast-latest

## 1. Episode dispatch primitive (playback layer)

- [x] 1.1 Add `ContextKind::Episode` to `spotify/types.rs` (doc: single-episode play via `uris=[...]`, no Connect auto-advance) and its `as_str()` arm (`"episode"`).
- [x] 1.2 In `spotify/playback.rs` `play_context`, route `Episode` through the `uris=[...]` body arm alongside `Track`; keep `Show` on `context_uri` (still used by the fallback path).
- [x] 1.3 Test `play_context_episode_uses_uris_body`: an `Episode` URI dispatches `{"uris": ["spotify:episode:..."]}`. Keep `play_context_show_uses_context_uri_body` (Show is still the fallback shape).

## 2. Latest-episode lookup primitive (client)

- [x] 2.1 Add `SpotifyClient::latest_episode(show_id) -> Result<Option<SearchResult>, SpotifyError>` in a new `spotify/episodes.rs` (GET `/v1/shows/{id}/episodes?limit=1`; parse position 0 → `SearchResult { uri, name, kind: Episode }`; `Ok(None)` on empty list). Wire the module into `spotify/mod.rs`.
- [x] 2.2 Add a `show_id_from_uri("spotify:show:<id>") -> Option<&str>` helper + unit test for malformed / non-show URIs.
- [x] 2.3 Test: one-item episode page → `Some(SearchResult)` with the episode URI and `ContextKind::Episode`.
- [x] 2.4 Test: empty `items` → `Ok(None)`; 5xx → `SpotifyError::Unreachable`.

## 3. Dedup the play composition (refactor — do BEFORE wiring policy)

- [x] 3.1 Extract the shared resolve→play middle of `play_spotify_handler` and `dispatch_play_spotify` into one helper taking the resolved `StructuredQuery` + the client/provider/listen-window handles, returning the success `SkillOutcome` fields (search → device lookup → play_context → provider switch). Leave the two entry points (`&self` method and `ctx.state` free function) as thin wrappers.
- [x] 3.2 Collapse the duplicated error mapping: `map_spotify_error` + `map_spotify_error_ctx` into one function over the shared handles; same for the `speak_*_failure` pair where they only differ by `self`.
- [x] 3.3 Run the existing spotify skill tests green against the refactor with no behaviour change (pure-refactor checkpoint).

## 4. Show → latest-episode policy (skill handler) — depends on 1, 2, 3

- [x] 4.1 In the shared helper from 3.1, after a `SearchOutcome::Pick` with `kind == Show`, call `latest_episode(show_id)`; on `Some`, replace the pick with the episode result; on `None`/`Err`, log and play the show pick via `context_uri` (fallback to Connect resume — Decision 1 / Risks). [Implemented as `expand_show_to_latest_episode`, called inside `resolve_and_play` which both entry points wrap.]
- [x] 4.2 Test (wiremock, via the shared helper): show pick → `/v1/shows/{id}/episodes` called → play dispatches the episode `uris=[...]` body. ~~Assert on BOTH entry points~~ → both entry points converge on `expand_show_to_latest_episode`; unit-tested at that shared seam (`expand_show_replaces_pick_with_latest_episode`) per the agreed "unit-test the helper directly" approach.
- [x] 4.3 Test: episodes lookup 5xx / empty → play falls back to the show `context_uri` body and still succeeds. (`expand_show_falls_back_to_show_on_5xx`, `..._on_empty_page`, plus `expand_non_show_passes_through_without_http`.)

## 5. Prompt: strip recency filler from `show`

- [x] 5.1 In `radiobox-common/src/skill_prompts.rs`, extend the filler-stripping rule so "latest"/"newest"/"the" are stripped from the `show` field; mirror it into the aggregator `SPOTIFY_PROMPT_FRAGMENT` (parity with the scoped prompt). [Also extended the scoped `SPOTIFY_SCOPED_SYSTEM_PROMPT` in skills/spotify.rs.]
- [x] 5.2 Update the prompt-parity unit tests in `skills/spotify.rs` (`scoped_prompt_*`, `prompt_fragment_*`) to assert the show filler-strip needle is present in both prompts. (`scoped_prompt_strips_show_recency_filler`, `prompt_fragment_strips_show_recency_filler`.)
- [x] 5.3 Add a corpus/snapshot row for "play the latest X podcast on spotify" → `show="X"`, matching the existing `play-*-podcast-on-spotify.snapshot.toml` fixtures under `tests/`. (`tests/fixtures/level4/play-the-latest-hard-fork-podcast-on-spotify.snapshot.toml`; not in `golden_set()` until a WAV is recorded, matching the other podcast fixtures.)

## 6. Validate & verify

- [x] 6.1 `openspec validate add-spotify-podcast-latest --strict` passes.
- [x] 6.2 `make test-local` green (orchestrator unit + skill tests). [Verified via `cargo test -p radiobox-orchestrator --lib` → 782 passed / 0 failed, + `cargo test -p radiobox-common` → 19 passed; `--test level4_e2e` → 2 passed.]
- [x] 6.3 UTM verification: "play the latest Hard Fork podcast" plays the most-recent episode (not the 2022 intro); update `.scratch/spotify-podcast-latest-episode/` with the activation. **[PASSED 2026-06-01 — `context_type:"episode"`, `spotify:episode:2GlihpS4mM2Hbu5Rq4R8GS` ("Interesting Times: Why Are We Still Driving?", Hard Fork's genuine latest cross-post, 2026-05-29). See `.scratch/spotify-podcast-latest-episode/03-utm-verification.md`.]**

## Critic findings (post-implementation review) — disposition

- **[Blocking, FIXED]** Stale dispatch comment in `play-the-latest-hard-fork-podcast-on-spotify.snapshot.toml` (said `context_uri`; actual is `{"uris":["spotify:episode:<id>"]}` with show-context only as fallback). Corrected.
- **[Should, FIXED]** Prompt-parity tests asserted only example words (`latest`/`newest`). Now also assert the strip *instruction* ("strip leading recency filler") and `the`, in both prompts.
- **[Should, DEFERRED]** No test drives `dispatch_play_spotify` (aggregator entry) end-to-end through `expand_show_to_latest_episode`. **Why deferred:** the show→episode behaviour IS tested at the shared seam (`expand_show_*` × 4, wiremock); both entry points are thin wrappers over the single `resolve_and_play` that calls the helper, so the aggregator path is correct by construction. An end-to-end test would need a wiremock-backed `spotify_client` injected into `ServerState` (no swap seam exists today) plus hand-rolled token + 5 endpoint mocks, since `with_endpoints`/`tests_common` are `pub(crate)`/`pub(super)`. Disproportionate scaffolding for a by-construction-correct path (`feedback_no_overengineering`).
- **[Blocking→reclassified Should, DEFERRED]** New + aggregator podcast fixtures not wired into `level4_e2e::golden_set()`. **Why deferred:** the level4 harness only validates fixture *schema* and asserts the golden WAV exists on disk — it runs no LLM/dispatch. Wiring a fixture without a recorded WAV makes `check_snapshot` fail ("golden WAV missing"); all 5 sibling podcast fixtures are unwired for this exact reason. The fixture is schema-valid (parses under `load_snapshot`). It gets wired when the family records the WAV — same lifecycle as the other podcast fixtures. Recency-strip behaviour is meanwhile guarded by the prompt-parity unit tests.
