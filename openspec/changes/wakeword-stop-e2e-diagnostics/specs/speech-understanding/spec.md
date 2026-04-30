## ADDED Requirements

### Requirement: Stop utterances resolve source-independently while playback is active

The speech-understanding pipeline SHALL resolve audio that says "stop" to `playback_control` action `stop` regardless of whether the utterance is supplied by CLI upload or by wake-word capture, and regardless of whether resolver playback is currently active.

#### Scenario: CLI stop audio resolves to playback control

- **WHEN** the operator posts `sounds/stop.wav` to orchestrator `/listen` with source `cli`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator response reports `tool` equal to `playback_control`
- **AND** the response result includes action `stop`
- **AND** the result includes `heard_text` for diagnosis

#### Scenario: Wakeword-captured stop audio resolves to the same command

- **WHEN** the wakeword service captures a post-wake utterance saying "stop"
- **AND** posts the captured WAV to orchestrator `/listen` with source `wakeword`
- **AND** resolver playback is currently `playing`
- **THEN** the orchestrator runs the same speech-understanding path as CLI audio
- **AND** the response resolves to `playback_control` action `stop`
- **AND** the source is treated as diagnostic metadata, not as a behavioral switch
