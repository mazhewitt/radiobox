## MODIFIED Requirements

### Requirement: Orchestrator stages

The orchestrator component SHALL emit spans for the following stages while handling a `/listen` request:

- `orch.recv` — outer span covering the entire `/listen` handler.
- `voice.asr` — covers the gRPC `Transcribe` call to the Mac Studio ASR server. Emitted on every `/listen` when `RADIOBOX_ASR_ENABLED=true`. `attrs.dur_ms` reflects the gRPC round-trip; `attrs.transcript_len` is an integer character count of the returned transcript. `attrs` MUST NOT contain the transcript text itself (per the bounded-scalars rule).
- `voice.regex_match` — covers the regex pre-parser run on the ASR transcript. Emitted on every `/listen` after a successful `voice.asr`. `attrs.matched` is a boolean; `attrs.tool` is the matched tool name (string) or the literal `"none"` if no pattern matched.
- `voice.intent` — covers the call to Ollama returning `ResolvedPlayable`. Emitted ONLY on the gemma path: i.e. when `RADIOBOX_ASR_ENABLED=false`, OR when `voice.regex_match.matched=false`, OR when `voice.asr.ok=false` and the configured fallback routes to gemma. The regex-fast-path SHALL NOT emit `voice.intent`.
- `orch.tts.confirm` — covers the optimistic confirmation TTS call (Play flow only).
- `orch.resolve` — covers the HTTP call to the resolver (`/play`, `/stop`, or `/resolve`).
- `orch.tts.error` — covers the error-message TTS call when a flow fails.

#### Scenario: Outer recv span wraps every /listen request

- **WHEN** the orchestrator receives `/listen`
- **THEN** an `orch.recv` span is emitted with `dur_ms` equal to the handler's total wall time
- **AND** `attrs` includes the resolved intent kind (e.g., `live_radio`, `programme`, `stop`) when known

#### Scenario: ASR span emitted on every /listen when ASR is enabled

- **WHEN** the orchestrator handles a `/listen` request
- **AND** `RADIOBOX_ASR_ENABLED=true`
- **THEN** a `voice.asr` span is emitted with `dur_ms` reflecting the gRPC round-trip
- **AND** `attrs.transcript_len` is an integer character count of the returned transcript
- **AND** `attrs` does NOT contain the transcript text or any user audio

#### Scenario: Regex-match span emitted after a successful ASR call

- **WHEN** the `voice.asr` span completes with `ok=true`
- **THEN** a `voice.regex_match` span is emitted next
- **AND** `attrs.matched` is a boolean
- **AND** `attrs.tool` is either a tool name (e.g. `"play_live_radio"`) or the literal `"none"`

#### Scenario: Voice-intent span is suppressed on the regex-fast path

- **WHEN** `voice.regex_match.attrs.matched` is `true`
- **THEN** no `voice.intent` span is emitted for that turn
- **AND** the orchestrator dispatches the matched command directly without calling Ollama

#### Scenario: Voice-intent span emitted on Ollama call (fallback path)

- **WHEN** the orchestrator calls Ollama for intent inference (because regex did not match, ASR is disabled, or ASR failed and fallback routes to gemma)
- **THEN** a `voice.intent` span is emitted with `dur_ms` reflecting the Ollama round-trip
- **AND** `attrs.model` records the Ollama model name

#### Scenario: Optimistic confirm TTS span emitted on Play flow

- **WHEN** the orchestrator executes the optimistic Play flow
- **THEN** an `orch.tts.confirm` span is emitted before `orch.resolve`
- **AND** `dur_ms` reflects the Piper round-trip for the confirmation utterance

#### Scenario: Resolve span emitted on every resolver call

- **WHEN** the orchestrator calls the resolver
- **THEN** an `orch.resolve` span is emitted with `attrs.endpoint` set to the called path

#### Scenario: Error TTS span emitted on failure paths only

- **WHEN** a flow fails in a way that triggers an error utterance (e.g., resolver failure on Play, unknown entity on Programme)
- **THEN** an `orch.tts.error` span is emitted

#### Scenario: Stop failure path emits no error TTS span

- **WHEN** the Stop flow fails (per `design/sequence-diagrams.md`, Stop is silent on failure)
- **THEN** no `orch.tts.error` span is emitted
- **AND** `orch.recv.attrs.outcome` records the failure kind

#### Scenario: ASR failure marked but does not stop the turn

- **WHEN** the gRPC `Transcribe` call fails (timeout, connection refused, server-side error)
- **THEN** the `voice.asr` span is emitted with `ok=false` and `attrs.error_kind` set to a bounded string (e.g. `"timeout"`, `"unavailable"`, `"server_error"`)
- **AND** the orchestrator falls back per `RADIOBOX_ASR_FALLBACK`
- **AND** the subsequent fallback path's spans (`voice.intent` etc.) are emitted as if ASR were disabled
