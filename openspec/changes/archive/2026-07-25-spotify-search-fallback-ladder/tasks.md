## 1. Search fallback ladder (TDD)

- [x] 1.1 Write failing wiremock tests in new
  `crates/radiobox-orchestrator/src/skills/spotify_search_fallback_tests.rs`
  (registered in `skills/mod.rs`), driving the full `dispatch_play_spotify`
  composition (search → device lookup → transfer → play):
  `f6_replay_structured_miss_freetext_hit_plays`,
  `structured_hit_issues_exactly_one_search_call`,
  `both_rungs_empty_keeps_existing_no_results_error`,
  `bare_play_does_not_invoke_the_search_ladder`. Verified red against the
  pre-change `search_structured` (single attempt, no fallback) by stashing
  the `search.rs` implementation: `f6_replay_structured_miss_freetext_hit_plays`
  failed with `SkillFailure { kind: UnknownEntity, message:
  "spotify_no_results", .. }` (no second search call was ever issued, so
  the free-text mock was never hit); the other three passed unchanged on
  both old and new code, confirming they isolate the new-behaviour test
  and act as regression guards.
- [x] 1.2 `crates/radiobox-orchestrator/src/spotify/search.rs`:
  `SpotifyClient::search_structured` now delegates each HTTP attempt to a
  new private `run_search(q, query_str, types, rung)` helper. On a
  `SearchOutcome::Empty` structured attempt (rung `"structured"`), builds
  a free-text `q=` via new `build_freetext_query(&StructuredQuery)` (same
  field precedence as `build_search_query`, joined as plain words, no
  `field:` qualifiers, no quoting) and — only when it differs from the
  structured `q=` already sent — retries once (rung `"freetext"`) against
  the same `type=`. `run_search` logs one line per attempt (`target:
  "spotify"`, event `spotify search attempt`, fields `rung`/`q`/`types`
  and `hit` on success, `status` on an HTTP error).
- [x] 1.3 `cargo test -p radiobox-orchestrator --lib
  spotify_search_fallback_tests` green (4/4 initially; 7/7 after the
  critic-review additions in section 4 below); full existing
  `spotify::search` unit-test suite (24 tests) unaffected — the ladder
  only changes behaviour on an `Empty` structured outcome, which none of
  those field-builder / Pick-path tests exercise with `.expect(1)` strict
  single-call assertions on a matching `q=`.

## 2. OpenSpec change

- [x] 2.1 `proposal.md` — Why (F6 Loki diagnosis, both turns quoted), the
  ladder decision, why the free-text rung is a no-op for artist/playlist/
  show/freeform searches, the rejected raw-`heard_text` third rung, and
  how this delta composes with the pending `spotify-bare-play-resume`
  delta (same requirement, disjoint paragraphs/scenarios, based on its
  full requirement text).
- [x] 2.2 `specs/spotify-playback/spec.md` delta — MODIFIED "Voice-
  initiated Spotify track, album, artist, and playlist playback"
  requirement, based on `spotify-bare-play-resume`'s full requirement text
  (that delta is still pending, not yet in the main spec) plus this
  change's fallback-ladder sentence and three new scenarios.
- [x] 2.3 `openspec validate spotify-search-fallback-ladder --strict`.

## 3. Verify

- [x] 3.1 `cargo test -p radiobox-orchestrator` (full crate) green.
- [x] 3.2 `make test-local` — full local gate, exit 0.
- [x] 3.3 `make test-all` (local + Fusion VM) before calling this done,
  per repo convention. — Done 2026-07-25 (end-of-loop gate): make test-all green — local leg + VM e2e make-exit=0.

## 4. Critic review follow-ups

- [x] 4.1 (Blocker) `build_freetext_query` didn't mirror
  `build_search_query`'s `show`-dominance short-circuit: a stray secondary
  field (e.g. a hallucinated `artist`) alongside a dominant `show` made the
  structured `q=` short-circuit to the show name alone while the free-text
  rendering naively joined every set field — the mismatch defeated the
  skip-when-identical guard and could send a broadened `type=show`
  relevance search built from a garbled query, risking a match on a
  DIFFERENT show and playing its latest episode. Fixed by mirroring the
  short-circuit in `build_freetext_query` (and excluding `show` from its
  non-short-circuited field loop, matching `build_search_query`'s
  behaviour exactly) and correcting the doc comment, which previously
  asserted a safety property the code didn't have. Added
  `show_dominant_stray_field_structured_miss_sends_no_second_search`.
  Verified red by reverting just the short-circuit mirror: the test failed
  with wiremock reporting 2 matched requests against an `.expect(1)` mock
  (`GET /v1/search?...q=Hard%20Fork` then a second `GET
  /v1/search?...q=some%20hallucinated%20person%20Hard%20Fork`) — exactly
  the garbled-query symptom the blocker described. Restored the fix
  (green, 7/7 in the test file).
- [x] 4.2 (Should-fix) Ladder coverage was track-only. Added
  `album_freetext_hit_plays` (structured `album:"Sam's Town"` misses,
  free-text `Sam's Town` hits, plays) and
  `track_with_misheard_artist_both_rungs_miss_returns_existing_error` (a
  misheard-artist shape: structured `track:"X" artist:Y` misses, free-text
  `X Y` — still artist-poisoned — also misses; documents that the ladder
  does NOT attempt a third artist-stripped rung, so a genuinely wrong
  artist stays the existing `NoResults` error).
- [x] 4.3 (Should-fix) `proposal.md`'s "When the free-text rung actually
  differs" section misstated the mechanism as quoting. Corrected: the real
  differentiator is whether `build_search_query` emits the field via
  `push_field` (always `name:`-prefixed) at all — `genre:jazz` vs
  free-text `jazz` already differ with no quoting involved. Also
  documented the show short-circuit mirroring explicitly in this section.
- [x] 4.4 `cargo test -p radiobox-orchestrator` (full crate) green after
  the fix; `make test-local` re-run, exit 0;
  `openspec validate spotify-search-fallback-ladder --strict` clean.
