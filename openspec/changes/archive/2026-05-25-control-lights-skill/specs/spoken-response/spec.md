## ADDED Requirements

### Requirement: Light-control success and failure responses use Piper synthesis

Spoken confirmations for the `control_lights` skill SHALL be produced via the existing live Piper TTS surface (the same path used by weather, variable-duration timer responses, and other parameterised confirmations). Light-control responses SHALL NOT be served from the canned-WAV short-circuit pool — the set of `{zone × state}` combinations is expected to grow as additional zones are added, and a live-synthesis path keeps the deploy step from acquiring a per-zone bake artifact.

#### Scenario: Success template synthesised live
- **WHEN** a zone command succeeds and the orchestrator needs to confirm
- **THEN** the orchestrator submits `"{zone} lights {state}"` to Piper and dispatches the resulting WAV to the satellite

#### Scenario: Failure template synthesised live
- **WHEN** every device in a zone fails and the orchestrator needs to surface the failure
- **THEN** the orchestrator submits `"{zone} lights aren't responding"` to Piper and dispatches the resulting WAV to the satellite

### Requirement: Light-control spoken confirmations do not block the device command

The orchestrator SHALL issue the underlying Shelly / Hue device command(s) and the Piper synthesis request such that the device command is not gated on TTS readiness. The user-observable bulb-state change SHALL occur within the existing zone-level latency budget regardless of Piper cold-start jitter or queue depth.

#### Scenario: Piper is cold but the lights still flip on time
- **WHEN** the user says "kitchen lights on" after a long idle period and Piper has fully cold-started
- **THEN** the Shelly relays flip within the zone latency budget, and the spoken confirmation arrives some time later when Piper completes synthesis
