## Context

The S4 ship (`openspec/specs/spotify-playback/spec.md`, `crates/radiobox-orchestrator/src/spotify/mod.rs`) already implements:

- `StructuredQuery { track, album, artist, playlist, genre, year, query }` and `search_structured` with a deterministic cascade (track → album → playlist → genre/year → artist-exact-match fallback).
- `ContextKind::Track` with `PUT /v1/me/player/play` body `{ "uris": [<track_uri>] }` (vs `context_uri` for album/playlist/artist).
- The claim regex `\b(spotify|album|track|artist|playlist)\b` so utterances naming a music-account noun get routed to the Spotify skill even without the literal word "spotify".

What's NOT pinned: the scoped LLM prompt currently resolves `play X by Y` via lexical-cue guessing — "song-title shape vs album-shape" plus a tiebreaker "when in doubt, prefer track". Explicit nouns the user voices ("the **track** Wet Dream", "the Sam's Town **album**", "the Best of the Killers **playlist**") are not treated as definitive type signals. The aggregator-path prompt fragment (`SPOTIFY_PROMPT_FRAGMENT`) has the same gap.

The family's four representative phrasings are:

1. `Hey jarvis play the Sam's Town Album on Spotify` — explicit album marker.
2. `play Mr Brightside by the Killers on Spotify` — track-by-artist, no marker noun.
3. `play the "best of the Killers" playlist on Spotify` — explicit playlist marker.
4. `play the track Wet Dream by Wet Leg` — explicit track marker, no `spotify` keyword.

(2) is already spec'd. (1), (3), (4) work *probably*, but nothing pins them.

This change closes a prompt + test gap. No client surface changes.

## Goals / Non-Goals

**Goals:**

- When the utterance contains an explicit type-marker noun (`track`, `album`, `playlist`) adjacent to the target name, the scoped LLM and the aggregator both emit the matching structured field deterministically — no lexical-cue guessing.
- Each of the four representative family phrasings has fixture coverage against a wiremock Spotify so the full path (LLM tool call → `search_structured` → `play_context` body shape) doesn't drift silently.
- The `track`-keyword-anywhere routing for "play the track X by Y" (no `spotify` word) is spec'd, not just incidentally working via the claim regex.

**Non-Goals:**

- No new tool. No change to `play_spotify` schema, no new structured field, no new `ContextKind` variant.
- No change to the search builder or `resolve_outcome` cascade — the explicit-marker logic lives entirely in the prompt, not in Rust code.
- No reranking, no LLM-based disambiguation tier. Spotify's own relevance ordering + the existing cascade do the work; we only sharpen what the LLM emits.
- No change to the freeform fallback. The existing "X by Y → prefer track" tiebreaker stays as the fallback when no marker noun is present.
- No claim-regex change. `\b(spotify|album|track|artist|playlist)\b` already catches all four utterances.

## Decisions

### D1 — Marker rule lives in the prompt, not in code

The scoped prompt (`SPOTIFY_SCOPED_SYSTEM_PROMPT` in `crates/radiobox-orchestrator/src/skills/spotify.rs`) gets a new explicit rule:

> If the utterance contains the word `track` (e.g. "play the track X by Y", "play the X track"), set `track` from the title and `artist` if a `by` clause is present.
> If the utterance contains the word `album` (e.g. "play the album X", "play the X album"), set `album` from the title and `artist` if a `by` clause is present.
> If the utterance contains the word `playlist` (e.g. "play the playlist X", "play the X playlist"), set `playlist` from the title.
> The marker noun itself is stripped from every field value.

The same rule is added to `SPOTIFY_PROMPT_FRAGMENT` in `crates/radiobox-common/src/skill_prompts.rs` so the aggregator path produces the same call.

**Alternative considered: Rust-side regex preprocessor that extracts the field before the LLM runs.** Rejected. The LLM already extracts structured fields competently; we'd be duplicating work, and a regex-extractor introduces a second code path that can disagree with the LLM under edge cases. The prompt rule is one source of truth and rides on the existing scoped LLM call.

### D2 — "X by Y" tiebreaker is preserved, not replaced

The existing rule — "When the user says 'X by Y', decide whether X is a track or album by lexical cues; when in doubt, prefer `track`" — stays. It handles utterance (2) `play Mr Brightside by the Killers on Spotify` where no marker noun is present. The new explicit-marker rule is additive: it takes precedence ONLY when the marker noun appears.

**Alternative considered: drop the tiebreaker entirely and always require a marker.** Rejected — the user wouldn't actually say "play the track Mr Brightside" every time, and the lexical fallback works well enough for "X by Y" today.

### D3 — Strip the marker noun from the field value

`play the track Wet Dream by Wet Leg` must produce `track="Wet Dream"`, not `track="track Wet Dream"`. The prompt spells out "the marker noun itself is stripped from every field value" and the field schema descriptions in `play_spotify_schema()` get a brief note ("e.g. 'play the track Wet Dream by Wet Leg' → track='Wet Dream', artist='Wet Leg'").

**Alternative considered: post-process the LLM output in Rust to strip the marker.** Rejected — same reason as D1; once the prompt is clear the LLM strips reliably, and we avoid a second code path.

### D4 — Spec scenarios are added, not rewritten

The existing "User asks to play a track 'by' a specific artist" scenario stays as-is (it covers utterance 2). Three new scenarios are appended under the same requirement, one per explicit marker (album, playlist, track-with-`the-track`-prefix). The track scenario notably omits the `spotify` keyword to lock in the claim-regex-anywhere behaviour.

### D5 — Fixture tests, not E2E

The new tests live in `crates/radiobox-orchestrator/src/spotify/tests.rs` alongside the existing `search_track_field_picks_top_track`, `search_album_field_picks_top_album`, etc. They run against a wiremock Spotify and verify the `StructuredQuery → search URL → resolve_outcome → ContextKind → play_context body shape` path.

The LLM call itself stays uncovered by unit tests (per the existing test file's comment: "The actual LLM call is covered by the broader fixture / E2E suite"). The prompt-shape tests in `skills/spotify.rs::tests` get one new assertion per marker rule so that future prompt edits surface as failing unit tests, not as silent regressions.

**Alternative considered: end-to-end test via the orchestrator HTTP surface with a mocked Ollama.** Rejected for this change — the E2E suite is the right place but slower to add; the four phrasings already exercise the structured-fields path that's covered today. Adding E2E coverage is a follow-up if the unit-level fixtures prove insufficient.

### D6 — Scratch note housekeeping

`.scratch/spotify-deferred-followups/README.md` "Single-track playback" section is removed (or marked "superseded by spotify-explicit-type-markers 2026-05-19"). The deferred work it described — extending `SearchOutcome` to carry a track context — was already shipped as part of the structured-fields refactor; only the disambiguation rule remained, and that's what this change adds.

## Risks / Trade-offs

- **Prompt edits can degrade other phrasings.** Mitigated by:
  - keeping the existing "X by Y → prefer track" rule unchanged (the new rule is purely additive);
  - adding prompt-shape unit tests (e.g. `scoped_prompt_mentions_track_marker_rule`) so a future prompt edit that drops the marker rule fails the suite;
  - fixture tests covering the four phrasings.
- **"Best of the Killers" is a `Spotify`-owned playlist; user-created variants exist with similar names.** The existing playlist resolver prefers Spotify-owned playlists when set, falling back to top playlist. This change doesn't alter that — but if the family says "play **my** Best of the Killers playlist" we'll mis-route to the official one. Out of scope; not in today's phrasings.
- **Marker noun ambiguity in BBC programmes.** The claim regex already catches `album`/`track`/`playlist`/`artist` for any utterance; in principle a BBC programme called "The Album Show" would mis-route to Spotify. The existing memory `project_spotify_disambiguation` records this trade-off; today the household's BBC vocabulary doesn't collide. No change here.
- **LLM does not honour the new rule reliably.** Falls back to the existing "X by Y → prefer track" tiebreaker — the same behaviour we have today. Worst case: this change is a no-op rather than a regression.

## Migration Plan

- No deployment changes. The orchestrator container's binary changes (prompt strings + tests), but no schema, no token, no Quadlet unit changes.
- Rollout: standard `make deploy-pi` and `make deploy-utm` once tests pass.
- Rollback: revert the commit — no data migration, no state to unwind.

## Open Questions

- Should the marker rule also handle the singular `play the song X` / `play the tune X` forms? **Tentative answer:** no — those aren't in today's family vocabulary, and the claim regex doesn't catch them (`song` / `tune` aren't music-account nouns). Park until requested.
- Should "play the **band** the Killers" / "play the **artist** Charli XCX" get a parallel `artist` marker? **Tentative answer:** no — the claim regex already catches `artist`, and the existing "artist alone" rule handles it ("play Charli XCX" works today). Adding a `the artist` marker is purely cosmetic until a family member is observed to use it.
