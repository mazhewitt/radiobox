## MODIFIED Requirements

### Requirement: PlaybackControlSkill claims new playback verbs via regex

The orchestrator's `PlaybackControlSkill` SHALL claim the following utterance patterns via regex fast-path (no LLM call, no picker), mapping each to the corresponding `PlaybackAction`:

| Pattern (after `normalise_utterance`) | PlaybackAction |
|---------------------------------------|----------------|
| `previous` \| `previous track` \| `go back` | `Previous` |
| `restart` \| `restart the track` \| `restart the episode` \| `restart the programme` \| `rewind to the beginning` \| `rewind to the start` \| `start over` \| `play it again` \| `play again` | `Restart` |
| `back to live` \| `go live` \| `return to live` \| `catch up` \| `catch up to live` | `BackToLive` |
| `louder` \| `turn it up` \| `turn that up` \| `volume up` | `VolumeUp` |
| `quieter` \| `turn it down` \| `turn that down` \| `volume down` | `VolumeDown` |
| `next` \| `skip` | `Next` |

The regex SHALL be anchored (`^...$`) against the normalised utterance, mirroring the existing patterns. A claim by this skill SHALL bypass the picker and the LLM aggregator.

The `BackToLive` patterns SHALL NOT include the bare word `live` alone — this avoids collisions with potential future "play live <station>" utterance shapes and with conversational uses of the word. Patterns require at least two words to claim.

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

#### Scenario: "back to live" claims to PlaybackControlSkill with PlaybackAction::BackToLive

- **WHEN** the orchestrator receives an utterance `"back to live"` (or `"go live"`, `"return to live"`, `"catch up"`, `"catch up to live"`)
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::BackToLive`
- **AND** the picker is not invoked
- **AND** the LLM aggregator is not invoked
- **AND** the response routes through the back-to-live dispatch path for the current provider (per the `playback` capability's "BBC live back-to-live routing" requirement)

#### Scenario: Bare "live" does NOT claim to PlaybackControlSkill

- **WHEN** the orchestrator receives the single-word utterance `"live"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `None` (no claim)
- **AND** routing falls through to subsequent skills / the picker / the aggregator

## ADDED Requirements

### Requirement: PlaybackControlSkill BackToLive claim takes precedence over BBC/Spotify keyword claims

Where a `PlaybackControlSkill` `BackToLive` regex matches, the orchestrator SHALL NOT also try `SpotifySkill` or `BbcSkill` for the same utterance. This is enforced by the existing skill iteration order, which places `PlaybackControlSkill` ahead of `BbcSkill` and `SpotifySkill` in the dispatch list.

The collision case for BackToLive is subtle: `BbcSkill::claim` matches utterances containing `\bbbc\b` — but no `BackToLive` pattern listed in the modified requirement above contains "bbc", so no current collision exists. This precedence requirement is documented to prevent future regression if `BackToLive` patterns expand or `BbcSkill`'s keyword set changes.

#### Scenario: "back to live" does not trigger a BBC live-station claim

- **WHEN** `current_provider == Bbc` and Radio 4 is playing
- **AND** the orchestrator receives `"back to live"`
- **THEN** `PlaybackControlSkill` claims first with `PlaybackAction::BackToLive`
- **AND** `BbcSkill::try_dispatch` is not invoked
- **AND** the orchestrator dispatches through the back-to-live path, not a fresh live-radio play
