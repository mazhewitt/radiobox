# Proposal: structured Spotify search falls back to a free-text retry

## Why

F6 (`.scratch/voice-reliability/05-spotify-entity-and-bare-play.md`),
diagnosed via prod Loki logs 2026-07-25:

- FAILED turn `9ab74a74` 2026-07-24T17:59Z — raw transcript "jarvis, play
  music fashion film on spotify." → stripped "play music fashion film on
  spotify." → `route_path=claimed` (spotify regex claim) → scoped gemma
  intent (skill=spotify, 4038ms) → search → `orch.recv
  outcome=unknown_entity ok=false` + `orch.tts.error`. The utterance
  carried **no artist**.
- WORKED turn `cdbef4f0` 2026-07-24T18:18Z — transcript "playing music
  fashion film by charli xcx." → picker → aggregator_fallthrough → played
  fine. The utterance carried **the artist**.

Conclusion: the track WAS resolvable — the same content played fine 19
minutes later. The scoped extraction on the failing turn yielded a
title-only structured field (`track:"music fashion film"`, no `artist`),
`search_structured`'s single field-filtered attempt against Spotify
returned an empty tracks page, and that `Empty` outcome propagated straight
to `SpotifyError::NoResults` → the spoken `unknown_entity` error, with no
fallback attempted. The fix is a fallback ladder in the search layer, not
extraction surgery on the intent prompt (per the issue's recorded
direction) — Spotify's field-filtered search (`track:"..."`) is measurably
less forgiving than its plain-words relevance search for the same query
text, and a single title with no artist is exactly the shape that trips it.

### Observability gap fixed alongside

Diagnosing this took reading two whole turns' worth of Loki spans because
**nothing logs the extracted `StructuredQuery` or the serialised Spotify
search `q=`** — the intent tool's arguments are unrecoverable from Loki
once the LLM call returns. This change adds one log line per search
attempt (`target: "spotify"`, event `spotify search attempt`) carrying the
serialised `q`, `type=`, which ladder rung (`structured` / `freetext`), and
hit/miss — greppable input for the nightly search-quality audit (issue 06)
and for diagnosing the next version of this failure without a full Loki
turn-by-turn reconstruction.

## Decision

`SpotifyClient::search_structured` (`crates/radiobox-orchestrator/src/
spotify/search.rs`) tries the existing field-filtered query first (rung
`"structured"`). If that comes back `SearchOutcome::Empty` **and** the
free-text rendering of the same fields differs from what was already sent,
retry **once** (rung `"freetext"`) against the SAME `type=` selection —
same dominant-field logic, same response-resolution cascade
(`resolve_outcome`) — but with `q=` built as the filled fields joined as
plain words: no `field:` qualifiers, no quoting. If the free-text retry
is also `Empty` (or is skipped because it's identical to the structured
`q=`), behaviour is unchanged: `SpotifyError::NoResults` → the existing
"I couldn't find anything for `<query>`." spoken error.

This keeps the ladder entirely inside the client/query-builder layer:
`resolve_and_play`'s step 1 (`crates/radiobox-orchestrator/src/skills/
spotify.rs`) still makes a single call to `search_structured` — its Empty
→ `NoResults` → `map_spotify_error_ctx` path is unchanged code, just now
only reached once BOTH rungs have missed.

### When the free-text rung actually differs (and when it's a no-op)

The free-text rendering only diverges from the structured `q=` for fields
`build_search_query` emits through `push_field` — i.e. a `track` or
`album` field (optionally with an `artist:` filter alongside them), or a
`genre`/`year` combination. `push_field` always prefixes with `name:` and
quotes multi-word values, so its output never matches the corresponding
bare word(s) `build_freetext_query` produces for the same field. Quoting
is incidental to this, not the mechanism: `genre:jazz` vs free-text `jazz`
already differ with no quotes involved, purely because one is
field-prefixed and the other isn't. `build_freetext_query` mirrors
`build_search_query`'s show short-circuit exactly (a show-dominant query's
free-text rendering is the show name alone, with any stray secondary field
ignored — see the safety note in `build_freetext_query`'s doc comment), so
that case is a genuine byte-identical no-op rather than a field that
happens to render the same. For `artist`-only, `playlist`-only, and
freeform-`query` searches, `build_search_query` pushes the value as a bare
word too (no `push_field` call at all) — the free-text rendering is
byte-identical, so the ladder detects this (`freetext_query == query_str`)
and skips the wasted second HTTP call. This is why F6's exact shape
(title-only `track`, no `artist`) is the scenario that benefits: it's
precisely the case where Spotify's field-filtered search is strictest and
the plain-words search is most forgiving.

### Rejected: a third rung using raw `heard_text`

The issue's direction offered "pass the raw utterance to search when
structured extraction yields a low-hit query" as an alternative. Rejected
for this change: `heard_text` still carries "on spotify" / wake-phrase /
filler words the scoped LLM is meant to strip, so a raw-utterance search
would frequently perform WORSE than the free-text rung built from the
already-extracted, filler-stripped fields (e.g. "play music fashion film
on spotify" vs the clean "music fashion film"). It also has no principled
stopping point — if the free-text field rung and a raw-heard-text rung
both miss, adding a third attempt just delays the same terminal
`NoResults` error while adding another HTTP round-trip to every genuinely-
no-match turn. If the nightly audit (issue 06) shows a real corpus of
misses where the free-text field rung ALSO misses but the raw utterance
would have hit, that's grounds for a follow-up change with real Loki
evidence — deferred, not built speculatively here.

### Composing with `spotify-bare-play-resume`

`spotify-bare-play-resume` (F10, pending — not yet archived) also modifies
the "Voice-initiated Spotify track, album, artist, and playlist playback"
requirement, adding the bare-`play_spotify` resume/clarify paragraphs and
five new scenarios. This change's delta is based on that pending delta's
full requirement text (not the archived main spec, which doesn't have F10
yet) — the requirement body below includes F10's bare-play paragraphs
unmodified, plus this change's fallback-ladder sentence inserted where the
search-builder behaviour is described, plus three new scenarios appended
after F10's. The two deltas don't collide: F10 only touches the
`q.is_empty()` branch (never reaches `search_structured` at all — see the
regression test below); this change only touches the `q.is_empty() ==
false` search path. When `spotify-bare-play-resume` archives first, this
delta will need re-basing onto the merged main spec text (mechanical —
same requirement, disjoint scenario/paragraph sets).

## What Changes

- `crates/radiobox-orchestrator/src/spotify/search.rs`:
  - `SpotifyClient::search_structured` now runs the structured attempt via
    a new private `run_search(q, query_str, types, rung)` helper, and on
    `SearchOutcome::Empty` retries once via the same helper with a
    free-text `q=` when it differs from the structured one.
  - New `build_freetext_query(&StructuredQuery) -> String` — same field
    precedence as `build_search_query`, joined as plain words, no `field:`
    qualifiers, no quoting.
  - `run_search` logs one line per attempt: `target: "spotify"`, fields
    `rung`, `q`, `types`, and (on success) `hit` — a warn-level line on
    HTTP error status, an info-level line with `hit` on a parsed response.
- `crates/radiobox-orchestrator/src/skills/spotify.rs`: doc-comment update
  only (the "1. Structured search" step comment now mentions the fallback
  ladder lives in the client) — `resolve_and_play`'s code is unchanged.
- `crates/radiobox-orchestrator/src/skills/spotify_search_fallback_tests.rs`
  (new): wiremock coverage of the ladder through the full
  `dispatch_play_spotify` composition (search → device lookup → transfer →
  play), mirroring `spotify_bare_play_tests.rs` / `spotify_drift_tests.rs`.
- `openspec/specs/spotify-playback/spec.md`: the "Voice-initiated Spotify
  track, album, artist, and playlist playback" requirement is extended
  (MODIFIED) to describe the fallback-ladder behaviour, with new scenarios.

## Capabilities

### Modified Capabilities

- `spotify-playback`: extend the "Voice-initiated Spotify track, album,
  artist, and playlist playback" requirement so a structured search that
  returns no results is retried once as a free-text search against the
  same `type=` before the existing zero-result response applies.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/spotify/search.rs`,
  `crates/radiobox-orchestrator/src/skills/spotify.rs` (doc comment only).
  **Tests**: new
  `crates/radiobox-orchestrator/src/skills/spotify_search_fallback_tests.rs`,
  registered in `crates/radiobox-orchestrator/src/skills/mod.rs`. No
  cross-service HTTP contract changes (still `GET /v1/search`, same
  request shape, just possibly issued twice).
- **Observability**: adds the per-attempt search log line described above.
  No existing log line's shape changes.
- **Latency**: a structured miss now costs one extra sequential Spotify
  `/v1/search` round-trip before the spoken zero-result error (previously:
  immediate). Accepted — the alternative is either speaking "couldn't
  find anything" for content that WAS findable (the F6 bug), or a parallel
  fan-out of both rungs, which optimises the wrong case (misses are rarer
  than hits) for extra complexity.
- **No deploy/infra changes** — pure in-process Rust logic.
