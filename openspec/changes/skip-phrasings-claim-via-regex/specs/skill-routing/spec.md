## MODIFIED Requirements

### Requirement: PlaybackControlSkill claims new playback verbs via regex

The orchestrator's `PlaybackControlSkill` SHALL claim the following utterance patterns via regex fast-path (no LLM call, no picker), mapping each to the corresponding `PlaybackAction`:

| Pattern (after `normalise_utterance`) | PlaybackAction |
|---------------------------------------|----------------|
| `previous` \| `previous song` \| `previous track` \| `previous tune` \| `last song` \| `last track` \| `last tune` \| `go back` \| `go back a song` \| `go back a track`, each optionally followed by `please` | `Previous` |
| `restart` \| `restart the track` \| `restart the episode` \| `restart the programme` \| `rewind to the beginning` \| `rewind to the start` \| `start over` \| `play it again` \| `play again` | `Restart` |
| `back to live` \| `go live` \| `return to live` \| `catch up` \| `catch up to live` | `BackToLive` |
| `louder` \| `turn it up` \| `turn that up` \| `volume up` | `VolumeUp` |
| `quieter` \| `turn it down` \| `turn that down` \| `volume down` | `VolumeDown` |
| `next` \| `skip`, each optionally followed by `song` \| `track` \| `tune` with an optional `this` \| `that` \| `the` \| `a` before it (e.g. `skip this song`, `next track`, `skip the song`); `skip it` \| `skip this` \| `skip some`; each optionally followed by `please` | `Next` |
| `rewind <dur>` \| `go back <dur>` \| `skip back <dur>` | `SeekRelative { delta_s = -parse_duration(dur) }` |
| `forward <dur>` \| `fast forward <dur>` \| `skip ahead <dur>` \| `skip forward <dur>` | `SeekRelative { delta_s = +parse_duration(dur) }` |

`<dur>` is a duration phrase parseable by the shared `parse_duration` helper (originally from `skills/timer.rs`, promoted to a shared module by this change) — covering "10 seconds", "5 minutes", "an hour", "half an hour", "twenty-five minutes", number words 0–99, and unit aliases (sec/secs/min/mins/hr/hrs).

The `Next` and `Previous` patterns SHALL NOT include `one` or `episode`: "next one", "the previous one" and "previous episode" are BBC episode-stepping phrasings (see "BbcSkill claims bare episode-stepping phrasings via regex when BBC on-demand is current"). On the BBC provider the widened `Next`/`Previous` phrasings keep the existing "there's nothing to skip on the radio" refusal.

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

#### Scenario: "skip this song" claims Next via regex while Spotify is current
- **WHEN** Spotify is the current provider and the orchestrator receives "skip this song" (or "skip it", "skip this", "skip some", "next song", "next track", "skip please")
- **THEN** `PlaybackControlSkill` claims the turn via the regex fast path with `PlaybackAction::Next`
- **AND** the picker and the LLM aggregator are not invoked

#### Scenario: "next track" claims Next via regex while a BBC programme is current and is refused
- **WHEN** More or Less (BBC on-demand) is current and the user utters "next track" (or "skip the song please")
- **THEN** `PlaybackControlSkill` claims the turn with `via` = regex
- **AND** BBC returns the existing "there's nothing to skip on the radio" refusal with status `not_supported_for_provider`

#### Scenario: "last song" and "go back a track" claim Previous via regex
- **WHEN** the orchestrator receives "last song" (or "previous song", "go back a track")
- **THEN** `PlaybackControlSkill` claims the turn via the regex fast path with `PlaybackAction::Previous`
- **AND** "go back 5 minutes" still claims `SeekRelative { delta_s = -300 }`

#### Scenario: "next one", "previous episode" and Spotify track requests are not claimed by playback-control
- **WHEN** More or Less is current and the user utters "next one" or "previous episode"
- **THEN** `PlaybackControlSkill` does not claim the turn and `BbcSkill` claims it as an episode step
- **AND WHEN** the user utters "play the track creep" or "play the next track by radiohead on spotify"
- **THEN** `PlaybackControlSkill` does not claim the turn and `SpotifySkill` claims it
