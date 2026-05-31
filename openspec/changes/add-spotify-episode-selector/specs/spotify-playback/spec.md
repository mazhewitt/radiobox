## MODIFIED Requirements

### Requirement: Spotify show playback dispatches the latest episode, falling back to show context

When the search resolves to a Spotify show (`spotify:show:<id>`), the orchestrator SHALL by default fetch the show's most-recent episode and play that single episode, so that "play the podcast X" plays the latest episode rather than whatever Spotify Connect's resume heuristic would pick. The orchestrator SHALL fetch episodes via `GET /v1/shows/{id}/episodes` (a single page, newest-first) and, with no episode selector present, take the episode at position 0. It SHALL then issue `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:<episode_id>"]}` on the resolved `device_id` of the named librespot device (the same `{"uris": [...]}` body shape used for a single track — a `spotify:episode:<id>` URI SHALL NOT be dispatched via `context_uri`).

When an episode selector is present (the `episode` structured field, see the episode-selector requirement below), the orchestrator SHALL resolve the selected episode from the fetched page instead of position 0. When the selector resolves no episode, the orchestrator SHALL speak a specific "I couldn't find that episode" response and SHALL NOT play — it SHALL NOT silently fall back to the latest episode.

When the episode-list lookup itself fails (transport error, 5xx) or returns no episodes, the orchestrator SHALL fall back to playing the show context (`PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`) so the play still starts. The orchestrator SHALL NOT add the `user-read-playback-position` scope.

This show → episode expansion (default-latest, selector, and lookup-failure fallback) SHALL be identical on the regex-claim path and the aggregator (ASR-degraded safety-net) path.

#### Scenario: Latest episode plays by default

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork")` with no `episode` selector
- **AND** the `type=show` search resolves to `spotify:show:5L9aXxRO2X3iSJjvgFhEsa`
- **THEN** the orchestrator fetches `GET /v1/shows/5L9aXxRO2X3iSJjvgFhEsa/episodes`
- **AND** takes the episode at position 0 (e.g. `spotify:episode:LATEST`)
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:LATEST"]}` against the resolved `device_id`

#### Scenario: Episode URI uses the uris body, not context_uri

- **WHEN** the orchestrator plays a resolved `spotify:episode:<id>`
- **THEN** the play call body is `{"uris": ["spotify:episode:<id>"]}`
- **AND** the play call does NOT use `context_uri`

#### Scenario: Episode lookup failure falls back to the show context

- **WHEN** a show resolves to `spotify:show:<id>`
- **AND** `GET /v1/shows/<id>/episodes` fails or returns an empty `items` list
- **THEN** the orchestrator issues `PUT /v1/me/player/play` with `{"context_uri": "spotify:show:<id>"}`
- **AND** the play still starts on the librespot device

#### Scenario: Selector that resolves nothing speaks, does not fall back to latest

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "5")`
- **AND** the fetched episode page has fewer than 5 episodes
- **THEN** the orchestrator speaks "I couldn't find that episode."
- **AND** SHALL NOT issue any `PUT /v1/me/player/play`

#### Scenario: Episode selection is identical on the aggregator path

- **WHEN** the aggregator (ASR-degraded safety-net) path dispatches `play_spotify(show = "Hard Fork", episode = "previous")`
- **THEN** the orchestrator resolves the selected episode and plays `{"uris": ["spotify:episode:<id>"]}`
- **AND** the behaviour (default-latest, selector resolution, and the lookup-failure fallback) matches the regex-claim path

## ADDED Requirements

### Requirement: Spotify episode selector by position and relative date

The orchestrator SHALL accept an `episode` structured field on `play_spotify` that selects a specific episode of a resolved show by position/ordinal or by relative date. The scoped LLM SHALL extract the selector token into `episode` verbatim, stripped of the filler nouns "the" / "episode" / "one" (e.g. "play the previous Hard Fork episode" → `show = "Hard Fork", episode = "previous"`). The same extraction rule SHALL apply on the aggregator (ASR-degraded) path. The orchestrator SHALL classify the token deterministically (no LLM in the selection path) as one of: relative ordinal, absolute ordinal, or relative date; an unclassifiable token SHALL be treated as "no selector" (default latest).

Position/ordinal selection operates over the newest-first episode page:

- **Relative ordinals** ("previous" / "before" / "next" / "after") SHALL resolve against the currently-playing episode: the orchestrator reads `GET /v1/me/player/currently-playing`, locates that episode's index in the page, and steps to the older neighbour for "previous"/"before" (index **+1**, since the page is newest-first) or the newer neighbour for "next"/"after" (index **-1**). When nothing is playing, or the playing item is not in the page, the orchestrator SHALL speak "I couldn't find that episode." and SHALL NOT play.
- **Absolute ordinals** ("first" / "second" / "third" / "latest" / a bare number N) SHALL index the page directly, 1-based, newest-first ("first"/"latest" = position 0, "second" = position 1, "N" = position N-1). An out-of-range index SHALL speak "I couldn't find that episode." and SHALL NOT play.

Relative-date selection SHALL parse the token via a deterministic `parse_relative_date(token, today)` supporting "yesterday", weekday names (most recent past occurrence), "last \<weekday\>", and "last week" (7 days back). The orchestrator SHALL select the episode whose `release_date` is nearest on-or-before the target date. When the resolved show's `release_date_precision` is coarser than `day` (month/year only), date selection SHALL speak a specific "I can't pick an episode by day for that show." and SHALL NOT play. When no episode falls on or before the target date, the orchestrator SHALL speak "I couldn't find that episode." and SHALL NOT play.

#### Scenario: "previous" selects the older neighbour of the playing episode

- **GIVEN** Hard Fork's newest-first page is `[E5, E4, E3, ...]` and `E4` is currently playing
- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "previous")`
- **THEN** the orchestrator reads `GET /v1/me/player/currently-playing`, finds `E4` at index 1
- **AND** selects `E3` (index 2, the older neighbour)
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:E3"]}`

#### Scenario: Absolute ordinal indexes the newest-first page

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "second")`
- **AND** the page is `[E5, E4, E3, ...]`
- **THEN** the orchestrator selects `E4` (position 1, 1-based newest-first)
- **AND** issues `PUT /v1/me/player/play` with `{"uris": ["spotify:episode:E4"]}`

#### Scenario: "yesterday" selects the episode released on or before yesterday

- **GIVEN** today is 2026-05-31 and Hard Fork episodes have `release_date` `2026-05-30`, `2026-05-28`, ... at day precision
- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "yesterday")`
- **THEN** `parse_relative_date("yesterday", 2026-05-31)` yields `2026-05-30`
- **AND** the orchestrator selects the episode with `release_date = 2026-05-30`
- **AND** issues `PUT /v1/me/player/play` with that episode's `uris`

#### Scenario: "Monday" selects the most recent past Monday's episode

- **GIVEN** today is Sunday 2026-05-31
- **WHEN** the orchestrator dispatches `play_spotify(show = "Pivot", episode = "Monday")`
- **THEN** `parse_relative_date("Monday", 2026-05-31)` yields the most recent past Monday `2026-05-25`
- **AND** the orchestrator selects the episode whose `release_date` is nearest on-or-before `2026-05-25`

#### Scenario: "previous" with nothing playing speaks an error

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork", episode = "previous")`
- **AND** `GET /v1/me/player/currently-playing` reports nothing playing (or an item not in the page)
- **THEN** the orchestrator speaks "I couldn't find that episode."
- **AND** SHALL NOT issue any `PUT /v1/me/player/play`

#### Scenario: Coarse release-date precision degrades date selection to an error

- **WHEN** the orchestrator dispatches `play_spotify(show = "Some Show", episode = "yesterday")`
- **AND** the resolved show's episodes report `release_date_precision = "month"`
- **THEN** the orchestrator speaks "I can't pick an episode by day for that show."
- **AND** SHALL NOT play

#### Scenario: No episode selector keeps the latest-episode default

- **WHEN** the orchestrator dispatches `play_spotify(show = "Hard Fork")` with no `episode` field
- **THEN** the orchestrator plays the latest episode (position 0) per the show-playback requirement
- **AND** SHALL NOT read `currently-playing` and SHALL NOT parse any date
