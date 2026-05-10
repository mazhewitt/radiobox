## ADDED Requirements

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

> The `i-didnt-catch-that.wav` asset was baked alongside the timer set above (it lived in `sounds/canned/manifest.toml` for the original pre-parser reject path). With the Gemma-tool dispatch (Decision 1, revised), no code path emits this WAV — the orchestrator returns whatever tool Gemma selected, including refusals via the existing no-tool-call error response. The WAV remains in the satellite image as a no-op; remove it from the manifest in a follow-up if it stays unreferenced.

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

### Requirement: Variable-duration timer responses use Piper synthesis

For timer responses where the spoken text contains a variable duration that cannot be enumerated at build time (e.g. "4 minutes and 5 seconds remaining"), the orchestrator SHALL invoke the existing Piper TTS path. The TTS-failure handling defined elsewhere in this capability SHALL apply unchanged — a Piper failure SHALL NOT cause the underlying timer query to fail.

#### Scenario: How-long-left query uses Piper

- **WHEN** the user says "how long left" and a timer has 245s remaining
- **THEN** the orchestrator computes the human-readable phrase "4 minutes and 5 seconds"
- **AND** invokes Piper to speak the phrase
- **AND** if Piper succeeds, the user hears the duration
- **AND** if Piper fails, the response envelope includes the TTS diagnostic and the timer query is still considered successful
