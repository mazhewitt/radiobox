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
| `rewind <dur>` \| `go back <dur>` \| `skip back <dur>` | `SeekRelative { delta_s = -parse_duration(dur) }` |
| `forward <dur>` \| `fast forward <dur>` \| `skip ahead <dur>` \| `skip forward <dur>` | `SeekRelative { delta_s = +parse_duration(dur) }` |

`<dur>` is a duration phrase parseable by the shared `parse_duration` helper (originally from `skills/timer.rs`, promoted to a shared module by this change) — covering "10 seconds", "5 minutes", "an hour", "half an hour", "twenty-five minutes", number words 0–99, and unit aliases (sec/secs/min/mins/hr/hrs).

The regex SHALL be anchored (`^...$`) against the normalised utterance, mirroring the existing patterns. A claim by this skill SHALL bypass the picker and the LLM aggregator.

The `BackToLive` patterns SHALL NOT include the bare word `live` alone — this avoids collisions with potential future "play live <station>" utterance shapes and with conversational uses of the word. Patterns require at least two words to claim.

Bare verbs (`rewind`, `forward`, `fast forward`, `skip back`, `skip forward`, `skip ahead`, `go back`) WITHOUT a duration phrase SHALL NOT claim under the `SeekRelative` patterns. (Note: `go back` and `previous` already claim under the `Previous` pattern when bare — that takes precedence here. Other bare seek verbs fall through to the LLM aggregator, which is expected to either supply a sensible delta or return `seek_relative { delta_s: 0 }`, triggering the orchestrator's `missing_amount` graceful refusal per the `playback` capability.)

If the regex captures a duration phrase but `parse_duration` returns `None` (unparseable, e.g. "rewind a bit"), the skill SHALL NOT claim — the utterance falls through to the LLM aggregator.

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

#### Scenario: "rewind 5 minutes" claims to PlaybackControlSkill with SeekRelative -300

- **WHEN** the orchestrator receives an utterance `"rewind 5 minutes"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with the resolved action `PlaybackAction::SeekRelative { delta_s: -300 }`
- **AND** the picker is not invoked
- **AND** the LLM aggregator is not invoked

#### Scenario: "go back 30 seconds" claims to PlaybackControlSkill with SeekRelative -30

- **WHEN** the orchestrator receives an utterance `"go back 30 seconds"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::SeekRelative { delta_s: -30 }`

#### Scenario: "skip forward 1 minute" claims to PlaybackControlSkill with SeekRelative +60

- **WHEN** the orchestrator receives an utterance `"skip forward 1 minute"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::SeekRelative { delta_s: 60 }`

#### Scenario: "rewind an hour" claims with the shared parse_duration

- **WHEN** the orchestrator receives an utterance `"rewind an hour"`
- **THEN** `parse_duration("an hour")` returns `Some(3600)`
- **AND** `PlaybackControlSkill::try_dispatch` returns `Some(Ok(...))` with `PlaybackAction::SeekRelative { delta_s: -3600 }`

#### Scenario: "fast forward twenty-five minutes" claims with a number word

- **WHEN** the orchestrator receives an utterance `"fast forward twenty-five minutes"`
- **THEN** `parse_duration("twenty-five minutes")` returns `Some(1500)`
- **AND** the resolved action is `PlaybackAction::SeekRelative { delta_s: 1500 }`

#### Scenario: Bare "rewind" does NOT claim, falls through to aggregator

- **WHEN** the orchestrator receives the single-word utterance `"rewind"`
- **THEN** `PlaybackControlSkill::try_dispatch` returns `None` for the SeekRelative patterns (the existing `Restart` pattern's `^rewind to the beginning$` is also a non-match)
- **AND** routing falls through to the LLM aggregator
- **AND** the aggregator's `playback_control` call with `seek_relative { delta_s: 0 }` (or missing `delta_s`) triggers the orchestrator's `missing_amount` graceful refusal

#### Scenario: "rewind a bit" does NOT claim (unparseable duration)

- **WHEN** the orchestrator receives an utterance `"rewind a bit"`
- **THEN** the regex captures `"a bit"` as `<dur>` but `parse_duration("a bit")` returns `None`
- **AND** `PlaybackControlSkill::try_dispatch` returns `None`
- **AND** routing falls through to the LLM aggregator
