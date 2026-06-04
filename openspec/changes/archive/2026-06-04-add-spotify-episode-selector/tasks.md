# Tasks: add-spotify-episode-selector

> Depends on add-spotify-podcast-latest being implemented (latest_episode, ContextKind::Episode, episode-URI dispatch, shared show→episode helper).

## 1. Episode list primitive (generalize latest_episode)

- [x] 1.1 Refactor `latest_episode(show_id)` → `list_episodes(show_id, limit)` in `spotify/episodes.rs`, returning a newest-first `Vec<EpisodeMeta { uri, name, release_date: Option<String>, release_date_precision: Option<String> }>`. Default `limit ≈ 50` (one page).
- [x] 1.2 Re-express `latest_episode` as `list_episodes(.., 1).first()` (or keep a thin wrapper) so `add-spotify-podcast-latest`'s no-selector path is unchanged; retarget its existing tests.
- [x] 1.3 Test: page parse maps `release_date` / `release_date_precision`; empty page → empty Vec; 5xx → `SpotifyError::Unreachable`.

## 2. Selector classification + parsers (pure functions)

- [x] 2.1 Add `classify_episode_selector(token) -> EpisodeSelector` (`RelativeOrdinal(Prev|Next)`, `AbsoluteOrdinal(usize)`, `RelativeDate(token)`, `Unrecognised`). Word-numbers ("first".."tenth") + digit "N"; "previous/before" and "next/after"; otherwise hand to date parser; else `Unrecognised`.
- [x] 2.2 Add `parse_relative_date(token, today: NaiveDate) -> Option<NaiveDate>` in a new `spotify/episode_date.rs`: "yesterday", weekday names (most recent past occurrence), "last <weekday>", "last week" (−7d). Pure; `today` injected (mirror `waste_schedule.rs`).
- [x] 2.3 Unit tests for both: ordinal direction (previous = older = +1 on newest-first), bare-number, word-number, weekday-from-Sunday, "last week", and `Unrecognised` for filler like "the".

## 3. Selection over the page (pure, given a fetched list + optional cursor)

- [x] 3.1 Add `select_episode(list, selector, playing_index: Option<usize>, today) -> Result<&EpisodeMeta, SelectErr>` where `SelectErr` distinguishes `OutOfRange`, `NothingPlaying`, `CoarsePrecision`, `NoEpisodeOnOrBeforeDate`.
- [x] 3.2 Relative ordinal: step ±1 from `playing_index`; `None` cursor → `NothingPlaying`. Absolute ordinal: 1-based newest-first index; over-range → `OutOfRange`.
- [x] 3.3 Relative date: if any episode `release_date_precision` coarser than `day` → `CoarsePrecision`; else nearest `release_date` on-or-before target, else `NoEpisodeOnOrBeforeDate`.
- [x] 3.4 Table-test the selection matrix against fixed fixtures.

## 4. Wire the selector into the shared show→episode helper

- [x] 4.1 In the shared helper (from `add-spotify-podcast-latest` task 3.1), when `kind == Show`: if `episode` selector present → `list_episodes` → classify → (read `currently_playing` only on relative-ordinal) → `select_episode`; else keep the latest (position 0) default.
- [x] 4.2 Map each `SelectErr` to a spoken response: `OutOfRange`/`NothingPlaying`/`NoEpisodeOnOrBeforeDate` → "I couldn't find that episode."; `CoarsePrecision` → "I can't pick an episode by day for that show." No silent latest-fallback when a selector was present.
- [x] 4.3 Tests (wiremock) on BOTH entry points (regex-claim handler + aggregator `dispatch_play_spotify`): "previous" with a playing cursor → correct episode `uris`; "second" → index 1; "yesterday" → date match; out-of-range → spoken error, no play.

## 5. Intent surface (`episode` field)

- [x] 5.1 Add `episode: Option<String>` to `StructuredQuery` (`spotify/types.rs`) and to `extract_structured_query` (`skills/spotify.rs`); include in `is_empty` / `display_label` as appropriate.
- [x] 5.2 Add `episode` to the `play_spotify` tool schema (`radiobox-common/src/skill_prompts.rs`) and a scoped-prompt rule: extract the selector token verbatim, strip "the"/"episode"/"one"; mirror into `SPOTIFY_PROMPT_FRAGMENT`.
- [x] 5.3 Update the prompt-parity tests (`scoped_prompt_*`, `prompt_fragment_*`) to assert the `episode` field + rule appear in both prompts; extend `play_spotify_schema_*` field-presence test.

## 6. Corpus / snapshots

- [x] 6.1 Add snapshot rows matching the existing `play-*-podcast-on-spotify.snapshot.toml` shape: "play the previous Hard Fork", "play episode 5 of Hard Fork", "play yesterday's Pivot", "play Monday's Pivot" → expected `show` + `episode`.
- [x] 6.2 Add a negative row: bare "play the podcast Hard Fork" → `episode` unset (guards against selector over-extraction).

## 7. Validate & verify

- [x] 7.1 `openspec validate add-spotify-episode-selector --strict` passes.
- [x] 7.2 `make test-local` green.
- [x] 7.3 UTM verification: confirmed on UTM — "previous" with nothing playing speaks the honest error (cursor-relative spec scenario), behaviour accepted as-designed; cursor-free selectors ("episode N", "yesterday's"/"Monday's") resolve cold.
