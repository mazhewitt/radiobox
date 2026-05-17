## ADDED Requirements

### Requirement: PlaybackControlSkill claims new playback verbs via regex

The orchestrator's `PlaybackControlSkill` SHALL claim the following utterance patterns via regex fast-path (no LLM call, no picker), mapping each to the corresponding `PlaybackAction`:

| Pattern (after `normalise_utterance`) | PlaybackAction |
|---------------------------------------|----------------|
| `previous` \| `previous track` \| `go back` | `Previous` |
| `restart` \| `restart the track` \| `restart the episode` \| `restart the programme` \| `rewind to the beginning` \| `rewind to the start` \| `start over` \| `play it again` \| `play again` | `Restart` |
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

Where a `PlaybackControlSkill` regex matches, the orchestrator SHALL NOT also try `SpotifySkill` (keyword regex `\b(spotify|album|track|artist|playlist)\b`) or `BbcSkill` (keyword `\bbbc\b`) for the same utterance. This is enforced by skill iteration order: the orchestrator's skill registration SHALL place `PlaybackControlSkill` ahead of `BbcSkill` and `SpotifySkill` in the dispatch list.

The collision is not theoretical: `SpotifySkill`'s keyword set includes `track`, `album`, `artist`, and `playlist`. Without precedence, utterances like `"restart the track"`, `"previous track"`, and `"restart the album"` (if family ever says it) would be stolen by `SpotifySkill` and routed to a music search instead of a playback control.

This precedence SHALL be covered by at least one router-level integration test that constructs a `SkillRouter` in production order and routes a colliding utterance through it; per-skill `claim()` tests in isolation are insufficient because they do not exercise iteration order.

#### Scenario: "play it again" does not trigger a new Spotify search

- **WHEN** `current_provider == Spotify` and a track is playing
- **AND** the orchestrator receives `"play it again"`
- **THEN** `PlaybackControlSkill` claims first with `PlaybackAction::Restart`
- **AND** `SpotifySkill::try_dispatch` is not invoked
- **AND** the Spotify Web API is called with `PUT /v1/me/player/seek?position_ms=0` (not `GET /v1/search`)
