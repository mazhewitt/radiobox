## ADDED Requirements

### Requirement: Wake-word fixture stop validates active-playback command dispatch

The wake-word fixture test suite SHALL include a fixture-mode check that starts playback, feeds a wake-word stop fixture through `radiobox-wakeword.service`, and verifies that playback stops through the standard `/listen` path.

#### Scenario: Fixture wake stop dispatches and stops playback

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** `radiobox-wakeword.service` is restarted with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing the wake phrase followed by "stop"
- **THEN** wakeword logs report a wake detection above the configured threshold
- **AND** wakeword logs report `dispatch to .../listen ok`
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** resolver `/state` eventually reports `idle` or `stopped`

#### Scenario: Missing wake stop fixture is an explicit skip

- **WHEN** the wake-word fixture stop E2E is run
- **AND** the configured wake stop fixture is absent on the guest
- **THEN** the test exits successfully with a `skip:` message naming the missing fixture path
- **AND** the test does not report a false failure against wake detection or playback control

### Requirement: Manual UTM wake-word stop validation is diagnosable

The UTM manual validation flow SHALL define an ordered checklist for testing "Hey Jarvis stop" with live ALSA input while playback is active, and SHALL identify the service boundary responsible for a failure.

#### Scenario: Manual live stop failure is classifiable

- **WHEN** the operator starts playback on the UTM VM and says "Hey Jarvis stop" into the configured ALSA capture device
- **THEN** the runbook requires checking wakeword logs for detection, wakeword logs for `/listen` dispatch, orchestrator logs for `/listen source=wakeword`, orchestrator response/tool logs for `playback_control stop`, resolver `/state`, and resolver/mpv process state
- **AND** the observed evidence classifies the failure as wake detection, dispatch, speech understanding, orchestrator playback-control forwarding, resolver stop, or mpv/audio-state cleanup
