# Spotify podcasts: episode-selection tiers

Status: ready-for-agent (Tier 1+2) / wontfix-for-now (Tier 3)
Reported: 2026-05-31
Reporter: mazda (follow-up scoping during add-spotify-podcast-latest)

## Context

"Specific episode" splits into three features of very different cost. The
`add-spotify-podcast-latest` change builds the substrate all three reuse
(`latest_episode` → `list_episodes`, `ContextKind::Episode`, episode-URI
dispatch, the show→episode handler branch). None of the below is rework.

## Tier 1 — positional / ordinal (LOW–MODERATE)

"the previous episode", "episode 5", "the second one", "next".
Index into a newest-first `list_episodes` page; previous/next resolve
against the `currently_playing` cursor. Deterministic, no LLM, no dates.

## Tier 2 — relative date (MODERATE)

"yesterday's", "Monday's", "last week's". Match a parsed `NaiveDate`
against episode `release_date` (nearest on-or-before), honouring
`release_date_precision`. Net-new is the utterance→date parser; `chrono`
is already a dep (see `waste_schedule.rs`).

→ Tier 1 + Tier 2 are drafted together as the OpenSpec change
  **`add-spotify-episode-selector`** (single `episode` field, classified
  orchestrator-side). Depends on `add-spotify-podcast-latest`.

## Tier 3 — content search (HIGH) — DEFERRED

"the episode about the OpenAI board", "the one with Sam Altman". This is
episode *search*, not selection: an LLM rerank over title+description
with the same accuracy/latency tradeoff that bit the artist/album rerank
(see memory `project_spotify` search-heuristics note), plus
disambiguation UX. Gate behind real family demand — single household, so
`activations` will show fast whether anyone asks this way. Do NOT bundle
into the selector slice.

## Related

- `openspec/changes/add-spotify-podcast-latest/` — latest-episode default + substrate.
- `openspec/changes/add-spotify-episode-selector/` — Tier 1 + Tier 2.
- `crates/radiobox-orchestrator/src/spotify/episodes.rs` — `list_episodes` lives here.
- `crates/radiobox-orchestrator/src/waste_schedule.rs` — `today: NaiveDate` pure-resolver pattern to mirror for the date parser.
