## MODIFIED Requirements

### Requirement: Satellite stages

The satellite component SHALL emit spans for the following stages on every wake-word turn:

- `wake.capture` — covers the interval from wake-word detection to end of audio buffer capture.
- `wake.dispatch` — covers the HTTP POST to the orchestrator's `/listen`, from request start to response received.

The live-capture span SHALL additionally carry `wake_to_command_gap_ms` (integer
milliseconds): the gap between the OpenWakeWord detect event (`wake_detect_ns`) and
the first VAD chunk that exceeded threshold in the live capture
(`(first_speech_ns - wake_detect_ns) // 1_000_000`). This attribute SHALL be
emitted on whichever live-capture span the turn uses — both `wake.capture` and
`wake.capture_after_boop` (the post-confirmation-tone capture path) SHALL carry it.
The attribute SHALL be absent (not `0`, not `-1`) when no speech was captured, so
"no command" is distinguishable from "command at t=0". Adding this attribute SHALL
NOT change wake-model behaviour, thresholds, or dispatch paths.

#### Scenario: Capture span emitted on every wake

- **WHEN** the wake-word model fires
- **THEN** the satellite emits exactly one `wake.capture` span with `ok=true` if the buffer flushed cleanly
- **AND** `attrs` includes `wake_confidence` and `wake_model`

#### Scenario: Wake-to-command gap recorded when speech is captured

- **WHEN** a wake fires and the live capture sees a VAD chunk exceeding threshold at a known offset after the detect event
- **THEN** the live-capture span's `attrs.wake_to_command_gap_ms` equals that offset in integer milliseconds
- **AND** this holds whether the turn used `wake.capture` or `wake.capture_after_boop`

#### Scenario: Gap attribute absent when no speech is captured

- **WHEN** a wake fires but no VAD chunk exceeds threshold (no command spoken)
- **THEN** the `wake.capture` span omits `wake_to_command_gap_ms` entirely (it is not emitted as `0` or `-1`)

#### Scenario: Dispatch span captures network round-trip

- **WHEN** the satellite POSTs the captured WAV to `/listen`
- **THEN** the satellite emits exactly one `wake.dispatch` span
- **AND** `dur_ms` reflects the wall-clock between POST start and response received
- **AND** `ok` is true on HTTP 2xx, false otherwise
