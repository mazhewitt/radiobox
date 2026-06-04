# Design: add-spotify-episode-selector

## Context

`add-spotify-podcast-latest` adds, in the skill handler's shared show→episode helper:
- `latest_episode(show_id)` — fetches episode position 0 of `/v1/shows/{id}/episodes`.
- `ContextKind::Episode` + the `uris=[...]` dispatch shape in `play_context`.
- The branch: show pick → fetch episode → play episode URI (fallback to show `context_uri` on lookup failure).

This slice adds *which* episode to that branch. It reuses the same intent-extraction groove `show` cut (`StructuredQuery` field → tool schema → scoped prompt rule → `extract_structured_query` → both handler paths) and the same `/v1/shows/{id}/episodes` surface.

`chrono` is already a workspace dep (see `waste_schedule.rs`), but there is no utterance→`NaiveDate` parser ("yesterday" / "Monday" / "last week") in the tree — that is net-new and the bulk of this slice's cost.

## Goals / Non-Goals

**Goals**
- "previous" / "next" / "second" / "episode 5" select by position relative to the list (or the currently-playing cursor).
- "yesterday" / "Monday" / "last Tuesday" / "last week" select by release date.
- No `episode` selector → unchanged latest-episode behaviour.

**Non-Goals**
- Content-based episode search ("the episode about X", "the one with Y") — Tier 3, deferred until real demand; it is episode *search* with an LLM-rerank accuracy/latency cost.
- Absolute calendar dates ("May 3rd", "the 12th of June") — wait for demand; the relative forms cover the natural spoken cases.
- Cross-show "my latest podcast" / queue semantics — out of scope.

## Decision 1: One `episode` field carrying either an ordinal or a date token

**Context:** Ordinal and relative-date are two selection modes but one slot in the utterance ("play the **previous** / **yesterday's** Hard Fork").

**Options considered:**
- **Two fields (`episode_ordinal`, `episode_date`).** Rejected — more schema surface, and the LLM has to decide which to populate; the orchestrator can classify the single token deterministically.
- **One `episode` string field, classified orchestrator-side (chosen).** The LLM extracts the raw selector token; a deterministic parser decides ordinal vs date vs unparseable.

**Decision:** Single `episode: Option<String>` on `StructuredQuery`. The scoped prompt teaches the LLM to put the selector token there verbatim (stripped of "the"/"episode"/"one"). Orchestrator classifies.

**Consequences:** Keeps the LLM job simple (extraction, not classification — matches the existing field philosophy). The ordinal-vs-date decision is testable pure-function code.

## Decision 2: Generalize `latest_episode` → `list_episodes(show_id, limit)`

**Context:** Positional selection past index 0 and date matching both need more than one episode.

**Decision:** `latest_episode` becomes `list_episodes(show_id, limit=N)` returning a newest-first `Vec` of `(uri, name, release_date, release_date_precision)`; `latest_episode` is `list_episodes(..).first()`. Default `N≈50` (one page) — enough for "previous/next", recent ordinals, and several weeks of dates without paginating.

**Consequences:** One page covers the spoken cases. Deep back-catalogue ("episode 200") is accepted as out-of-reach this slice — speak "I couldn't find that episode" rather than paginate. Revisit only if asked.

## Decision 3: "previous"/"next" resolve against the playing cursor; ordinals against the list

**Context:** "previous episode" means relative to what's playing; "the second one" / "episode 5" means absolute position in the (newest-first) list.

**Decision:**
- Relative ordinals (previous/next/before/after) → read `currently_playing`, find its index in the list, step ±1.
- Absolute ordinals (first/second/third/N) → index directly (1-based, newest-first).
- If "previous/next" is asked with nothing playing (or the playing item isn't in the list), speak a specific error — do not guess.

**Consequences:** One `currently_playing` read only on the relative path. Absolute path stays a pure index. Both bounds-check → specific "couldn't find that episode".

## Decision 4: Relative-date parser is deterministic and pure

**Context:** Date understanding must not add LLM latency to the podcast turn, and must be unit-testable against a fixed "today".

**Decision:** A pure `parse_relative_date(token, today: NaiveDate) -> Option<NaiveDate>` ("yesterday", weekday names → most recent past occurrence, "last <weekday>", "last week" → 7 days back). Match against episodes' `release_date` (nearest on-or-before the target). Honour `release_date_precision`: a month/year-precision show degrades date selection to a specific "I can't pick by day for this show" error rather than a wrong guess.

**Consequences:** Fully testable with an injected `today` (mirrors `waste_schedule.rs`'s `today: NaiveDate` pattern). No timezone ambiguity in tests. Daily-vs-weekly cadence handled by nearest-on-or-before, not by guessing cadence.

## Decision 5: Resolution failure speaks, never silently falls back to latest

**Context:** If the user asked for "episode 5" and we played the latest instead, that is a silent wrong answer.

**Decision:** When an `episode` selector is present but resolves nothing (out-of-range, no episode on/before date, precision mismatch, nothing-playing for relative), the orchestrator speaks a specific "I couldn't find that episode" and does NOT play. The silent latest-fallback applies only to the no-selector default path and to the `list_episodes` lookup-failure case (per `add-spotify-podcast-latest`).

## Risks / Trade-offs

- **One extra `currently_playing` read** on the relative-ordinal path only. Accepted (already a cheap existing call).
- **Selector over-extraction.** The scoped prompt could set `episode` on utterances that aren't really selectors. Mitigate with corpus rows that pin both the positive selector cases and the bare "play the podcast X" → no-selector negative.
- **`release_date_precision` coarse shows.** Some shows report month/year only; date selection degrades to an honest error, not a wrong episode.
- **Back-catalogue depth.** One page (~50) only; deep ordinals/dates are an honest miss this slice.

## Migration Plan

Purely additive. `latest_episode` is refactored to `list_episodes(..).first()` with its existing tests retargeted; no behaviour change on the no-selector path. No deployed consumers.

## Open Questions

- Ordinal direction for "previous": newest-first list means "previous episode" (older) is index **+1**. Pin this explicitly in the spec scenarios to avoid an off-by-one. (Resolved in spec: previous = older = +1.)
