# Change: add-spotify-episode-selector

> Created: 2026-05-31
> Status: draft
> Depends on: add-spotify-podcast-latest (latest_episode, ContextKind::Episode, episode-URI dispatch, show→episode handler branch)

## Why

`add-spotify-podcast-latest` makes "play the podcast X" play the most-recent episode. The natural next ask is selecting a *specific* episode by position or date: "play the **previous** Hard Fork", "**episode 5**", "**yesterday's** episode", "**Monday's** Pivot". Today every podcast utterance collapses to "latest", so there is no way to reach the back catalogue by voice. This slice adds positional/ordinal and relative-date selection on top of the substrate the latest-episode change already builds.

Content-based episode search ("the episode about the OpenAI board") is deliberately **out of scope** — it is episode *search*, not selection, and carries an LLM-rerank accuracy/latency cost that should wait for real family demand.

## What Changes

- Add an `episode` selector field to the Spotify structured query: a positional/ordinal token ("previous", "next", "second", "5") **or** a relative-date token ("yesterday", "Monday", "last week").
- Generalize the latest-episode lookup into `list_episodes(show_id, limit=N)` (newest-first) and select from it:
  - **Positional/ordinal** — index into the list; "previous"/"next" resolve relative to the currently-playing episode (read via the existing `currently_playing`).
  - **Relative date** — match a parsed target `NaiveDate` against each episode's `release_date` (nearest on-or-before), honouring `release_date_precision`.
- Add a deterministic utterance→`NaiveDate` parser for "yesterday" / weekday names / "last <weekday>" / "last week". No LLM in the date path.
- When the selector resolves nothing (out-of-range index, no episode on/before the date), speak a specific "I couldn't find that episode" rather than silently falling back to latest.
- When no `episode` selector is present, behaviour is unchanged: latest episode (per `add-spotify-podcast-latest`).
- Not breaking: purely additive field + selection branch on the show→episode path; no deployed consumers.

## Capabilities

### Modified Capabilities
- `spotify-playback`: extends the "Spotify show playback dispatches the latest episode" requirement with an episode-selector path (positional/ordinal + relative-date); adds the `episode` structured field and its scoped-prompt extraction rule; mirrors the rule on the aggregator path.

## Impact

- Affected specs: `spotify-playback`
- Affected code:
  - `crates/radiobox-orchestrator/src/spotify/episodes.rs` (`list_episodes`; positional + date selection)
  - `crates/radiobox-orchestrator/src/spotify/episode_date.rs` (new — relative-date parser)
  - `crates/radiobox-orchestrator/src/spotify/types.rs` (`StructuredQuery.episode`)
  - `crates/radiobox-orchestrator/src/skills/spotify.rs` (selector branch in the shared show→episode helper; schema + extraction)
  - `crates/radiobox-common/src/skill_prompts.rs` (`episode` field extraction rule, both prompts)
- Development phase: Phase 3; targets Pi + UTM mirror. No content-tier / VPN change (Spotify is not geo-gated).
