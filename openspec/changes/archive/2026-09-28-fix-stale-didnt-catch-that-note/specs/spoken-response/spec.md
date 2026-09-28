## MODIFIED Requirements

### Requirement: Timer acknowledgements use canned WAVs, not Piper

For timer acknowledgements where the spoken text is fully fixed at deploy time, the orchestrator SHALL use pre-generated canned WAV files instead of invoking Piper TTS. This SHALL provide instant acknowledgement (no Piper synthesis latency, no TTS-service round-trip) and SHALL work even if the Piper container is unavailable.

The required canned WAVs SHALL be:
- "Timer set for one minute" through "Timer set for sixty minutes" (and common longer durations: 90m, 2h)
- "Timer cancelled"
- "Timer paused"
- "Timer resumed"
- "Added one minute" through "Added thirty minutes" (extension acknowledgements)
- "No timer running"
- "Stopped everything"

> The `i-didnt-catch-that.wav` asset stays baked in `[timers_fixed]` of `sounds/canned/manifest.toml`. The orchestrator never emits it — error phrases go through Piper `speak_error` — but the satellite plays it as the double no-speech-bail cue (capability `wake-word-loop`), so it SHALL stay in the manifest.

Canned WAVs SHALL be generated at image build time using the same Piper voice configured for the deployment, ensuring consistent vocal identity between canned and dynamic responses. They SHALL be served by the satellite's existing canned-ack playback handler (the same one used today for wake-word "I heard you" acks), with the WAV filename selected by the orchestrator's tool-dispatch arms in `execute_voice_resolved_command`.

> **Implementation note (open follow-up):** today the satellite's canned-ack handler picks a *random* WAV from a manifest. For timer commands the orchestrator returns a *specific* `canned_ack` filename in the response (e.g. `timer-set-10-minutes.wav`). Wiring the satellite to play that named WAV on demand requires either a new `POST /canned/play { wav_file }` endpoint mirroring the chime pattern, or having the orchestrator drive the satellite via the existing pipeline. This is documented as a follow-up in `tasks.md`; the WAVs themselves ship in the satellite image regardless.

#### Scenario: Timer set ack carries a canned WAV filename in the response

- **WHEN** Gemma emits `start_timer(duration_secs=600)` and the orchestrator dispatches it
- **THEN** the response envelope includes `canned_ack: "timer-set-10-minutes.wav"`
- **AND** the orchestrator does NOT invoke Piper for this acknowledgement
- **AND** the WAV is present at `/opt/radiobox/canned/timer-set-10-minutes.wav` inside the satellite image

#### Scenario: Cancel ack with Piper container down

- **GIVEN** the Piper container is stopped or unreachable
- **WHEN** the orchestrator handles a `cancel_timer` tool call
- **THEN** the response envelope carries `canned_ack: "timer-cancelled.wav"`
- **AND** the operation completes successfully
- **AND** no Piper-related error is logged (because Piper was never called for this command)

