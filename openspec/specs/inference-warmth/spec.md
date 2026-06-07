## Purpose

The orchestrator runs on the Pi while its inference dependencies — the whisper ASR server and the Ollama gemma voice model — run on the Mac Studio over WireGuard. Those services pay a cold-start cost (whisper Metal-kernel compilation + model residency; Ollama model load) on their first call after a (re)start or eviction. Inference-warmth keeps both services resident so the first user command after an idle gap (overnight, a Mac Studio restart, an ASR restart) is served warm rather than failing the client timeout or paying multi-second cold latency.

## Requirements

### Requirement: Orchestrator keeps Mac Studio inference services warm

The orchestrator SHALL proactively keep both Mac Studio inference services — the whisper ASR server (`RADIOBOX_ASR_URL`) and the Ollama gemma model (the voice model) — warm, so that the first user command after an idle gap (overnight, a Mac Studio restart, or an ASR server restart) does not pay a cold-start cost.

Warming SHALL occur both at orchestrator startup AND on a recurring interval, not at startup only. The recurring warm exists specifically to recover when a Mac Studio service starts *after* the orchestrator (e.g. Ollama is a manually-started GUI app with no autostart) — the next warm tick MUST pull the model resident before the user's first command.

#### Scenario: Warm runs at startup

- **WHEN** the orchestrator starts
- **THEN** it warms the gemma voice model and the ASR server before (or concurrently with) accepting the first wake-word turn
- **AND** opening the HTTP listener is not blocked on warm completion

#### Scenario: Warm recurs so a late-started service recovers

- **WHEN** a Mac Studio inference service was unreachable at orchestrator startup and becomes reachable later (e.g. Ollama is launched manually after a reboot)
- **THEN** a subsequent recurring warm tick makes that service's model resident
- **AND** the next user command is served warm without the user having paid the cold-start latency

#### Scenario: First command of the day is warm

- **WHEN** the system has been idle overnight and the user issues the first command of the morning
- **THEN** the ASR transcription completes within the client timeout (no `Timeout expired`)
- **AND** the intent call is served by an already-resident gemma model

### Requirement: ASR warmup is a throwaway transcription

The orchestrator's ASR warmup SHALL exercise the whisper Transcribe path with a small self-contained audio payload (not dependent on a runtime file) and discard the transcript. This forces the first-call Metal-kernel compilation and model residency cost to be paid by the warm task rather than by a user turn.

#### Scenario: ASR warmup transcribes and discards

- **WHEN** an ASR warm is triggered
- **THEN** the orchestrator submits a small embedded WAV to the ASR Transcribe RPC
- **AND** the returned transcript is discarded
- **AND** the subsequent first real transcription is warm

### Requirement: Warm failures are non-fatal

Warm operations SHALL be fire-and-forget with respect to request serving: a failed or unreachable warm (either service) MUST be logged and MUST NOT delay the HTTP listener, fail a user turn, or terminate the recurring warm loop.

#### Scenario: Unreachable service does not crash the warm loop

- **WHEN** a warm tick cannot reach the ASR server or Ollama
- **THEN** the failure is logged at warn level
- **AND** the recurring warm loop continues and retries on the next tick
- **AND** no user-facing request is affected
