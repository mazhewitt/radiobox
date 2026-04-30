## MODIFIED Requirements

### Requirement: Intent recognition from utterances

The system SHALL interpret a user utterance — supplied as either a text string, a WAV audio file uploaded by the CLI, or a WAV captured by the on-device wakeword service after a wake event — and emit a single structured command drawn from a fixed set of supported BBC audio operations: `play_live_radio`, `play_podcast`, `play_programme`, `search`, `playback_control`, and `now_playing`. The pipeline SHALL produce identical envelopes regardless of utterance source; the source is a diagnostic, not a behavioural switch.

#### Scenario: Text utterance requesting a live station

- **WHEN** the user runs `radiobox say "play Radio 4"`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`

#### Scenario: Audio utterance requesting a podcast

- **WHEN** the user runs `radiobox listen sounds/play-desert-island-discs.wav` and the audio says "Play Desert Island Discs"
- **THEN** the system produces a `play_podcast` command whose resolved programme corresponds to Desert Island Discs

#### Scenario: Wake-word-captured utterance requesting a live station

- **WHEN** the wakeword service detects a wake word and captures audio saying "play Radio 4"
- **AND** posts the captured WAV to `/listen` with `source=wakeword`
- **THEN** the system produces a `play_live_radio` command whose resolved station is `bbc_radio_fourfm`
- **AND** the command's envelope shape is identical to the CLI-uploaded WAV path

#### Scenario: Playback control utterance

- **WHEN** the user runs `radiobox say "pause"` (or supplies audio saying "pause" via either CLI or wakeword)
- **THEN** the system produces a `playback_control` command with action `pause`

#### Scenario: Conversational wrapping is ignored

- **WHEN** the user utters "Can you put on BBC Radio 4 please"
- **THEN** the system produces a `play_live_radio` command with station resolved to `bbc_radio_fourfm`, treating "can you" / "please" as conversational padding
