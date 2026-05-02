## ADDED Requirements

### Requirement: Voice stop E2E verifies resolver-owned playback termination

The deployed test suite SHALL include an end-to-end check that starts playback through the voice audio path and stops it through a second voice audio command, proving that playback-control `stop` reaches resolver-owned playback and leaves no active playback process.

#### Scenario: Lima fixture play then stop reaches idle state

- **WHEN** the operator runs the voice stop E2E against the Lima deploy target
- **AND** the test posts `sounds/play-desert-island-discs.wav` to orchestrator `/listen`
- **AND** resolver `/state` reports `playing`
- **AND** the test posts `sounds/stop.wav` to orchestrator `/listen`
- **THEN** the orchestrator response reports `tool` equal to `playback_control`
- **AND** the response result reports action `stop`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the resolver runtime has no active mpv playback process for the previous content

#### Scenario: UTM fixture play then stop uses the same assertions

- **WHEN** the operator runs the same voice stop E2E against the UTM deploy target through `VM_PROVIDER=ssh`
- **THEN** the test performs the same play, state, stop, state, and mpv-process assertions used for Lima
- **AND** any failure output identifies whether playback failed to start, the stop command failed to resolve, resolver `/stop` failed, or mpv remained active
