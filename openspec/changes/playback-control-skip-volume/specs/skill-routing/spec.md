## ADDED Requirements

### Requirement: PlaybackControlSkill claims new playback verbs via regex

The orchestrator's `PlaybackControlSkill` SHALL claim the following utterance patterns via regex fast-path (no LLM call, no picker), mapping each to the corresponding `PlaybackAction`:

| Pattern (after `normalise_utterance`) | PlaybackAction |
|---------------------------------------|----------------|
| `previous` \| `previous track` \| `go back` | `Previous` |
| `restart` \| `restart the track` \| `restart the episode` \| `rewind to the beginning` \| `rewind to the start` \| `start over` \| `play it again` \| `play again` | `Restart` |
| `louder` \| `turn it up` \| `turn that up` \| `volume up` | `VolumeUp` (already claimed; this requirement codifies the inventory) |
| `quieter` \| `turn it down` \| `turn that down` \| `volume down` | `VolumeDown` (already claimed) |
| `next` \| `skip` | `Next` (already claimed) |

The regex SHALL be anchored (`^...$`) against the normalised utterance, mirroring the existing `pause`/`resume`/`stop` patterns. A claim by this skill SHALL bypass the picker and the LLM aggregator.

#### Scenario: "previous" claims to PlaybackControlSkill with PlaybackAction::Previous

- **WHEN** the orchestrator receives an utterance `"previous"` (or `"previous track"` or `"go back"`)
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::Previous`
- **AND** the picker is not invoked
- **AND** the LLM aggregator is not invoked

#### Scenario: "restart the track" claims to PlaybackControlSkill with PlaybackAction::Restart

- **WHEN** the orchestrator receives an utterance `"restart the track"` (or any of the listed restart variants)
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::Restart`
- **AND** the picker is not invoked

#### Scenario: "play again" routes to restart, not to a content-provider replay

- **WHEN** the orchestrator receives an utterance `"play again"` (or `"play it again"`)
- **THEN** the utterance is claimed by `PlaybackControlSkill` as `PlaybackAction::Restart` — NOT by `BbcSkill` or `SpotifySkill` as a new playback request
- **AND** the response routes through the restart dispatch path for the current provider

### Requirement: PlaybackControlSkill claim takes precedence over BBC/Spotify keyword claims

Where a `PlaybackControlSkill` regex matches, the orchestrator SHALL NOT also try `SpotifySkill` (keyword `spotify`) or `BbcSkill` (keyword `bbc`) for the same utterance. The skill iteration order SHALL place `PlaybackControlSkill` ahead of the content-provider skills, so a bare `"restart"` or `"next"` never reaches them.

This protects against utterances like `"play it again"` being interpreted as a new BBC/Spotify play request rather than a restart of the current item.

#### Scenario: "play it again" does not trigger a new Spotify search

- **WHEN** `current_provider == Spotify` and a track is playing
- **AND** the orchestrator receives `"play it again"`
- **THEN** `PlaybackControlSkill` claims first with `PlaybackAction::Restart`
- **AND** `SpotifySkill::try_dispatch` is not invoked
- **AND** the Spotify Web API is called with `PUT /v1/me/player/seek?position_ms=0` (not `GET /v1/search`)
