## MODIFIED Requirements

### Requirement: Fixture input mode for CI and laptop dev

The service SHALL support a fixture input mode selected via `RADIOBOX_WAKE_INPUT=fixture`, in which a WAV file path read from `RADIOBOX_WAKE_FIXTURE_PATH` is fed through the same OpenWakeWord pipeline as live ALSA input. Behaviour after detection (capture window, dispatch, error handling) SHALL be identical to live mode. Fixture mode is the canonical CI input path and SHALL function on hosts that expose no audio hardware. The canonical fixture WAV checked into the repository (`sounds/wake-play-radio4.wav`) SHALL be a real human-voice recording — not synthesized speech — so that the verifier's confidence threshold reflects production detection rather than a synthesized-speech accommodation.

#### Scenario: Fixture mode produces a deterministic round-trip

- **WHEN** the service is started with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing a wake word followed by "play Radio 4"
- **THEN** OpenWakeWord detects the wake word in the fixture stream
- **AND** the service captures the post-wake window from the same fixture
- **AND** POSTs the captured WAV to `/listen` with `source=wakeword`

#### Scenario: Fixture mode starts cleanly on a guest with no /dev/snd

- **WHEN** the service runs with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** the host exposes no `/dev/snd` (e.g. Lima vz CI guest)
- **THEN** the service starts and runs the fixture without error
- **AND** the wakeword container does not require any audio device passthrough to function

#### Scenario: Fixture mode does not require a mic device

- **WHEN** the service runs with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** no ALSA capture device is available on the host
- **THEN** the service starts and runs the fixture without error

#### Scenario: Canonical fixture is a real-voice recording

- **WHEN** an operator inspects `sounds/wake-play-radio4.wav`
- **THEN** the file is a recording of a human voice saying the wake word followed by "play Radio 4"
- **AND** OpenWakeWord detects the wake word in this fixture at a confidence ≥ the production threshold configured in `RADIOBOX_WAKE_CONFIDENCE`
- **AND** the verifier's fixture round-trip probe uses the production threshold (not a synthesized-speech accommodation value)
