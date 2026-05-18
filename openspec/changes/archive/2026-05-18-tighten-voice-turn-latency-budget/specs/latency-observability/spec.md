## MODIFIED Requirements

### Requirement: Orchestrator stages

The orchestrator component SHALL emit spans for the following stages while handling a `/listen` request:

- `orch.recv` — outer span covering the entire `/listen` handler.
- `voice.asr` — covers the gRPC `Transcribe` call to the Mac Studio ASR server. Emitted on every `/listen`. `attrs.dur_ms` reflects the gRPC round-trip; `attrs.transcript_len` is an integer character count of the returned transcript. `attrs` MUST NOT contain the transcript text itself (per the bounded-scalars rule).
- `voice.regex_match` — covers the regex pre-parser run on the ASR transcript. Emitted on every `/listen` after a successful `voice.asr`. `attrs.matched` is a boolean; `attrs.tool` is the matched tool name (string) or the literal `"none"` if no pattern matched.
- `voice.intent` — covers a call to Ollama returning a tool call. Emitted on any path that reaches `ollama::chat` — i.e. when a skill makes a scoped LLM call (after its regex claim) OR when the aggregator runs (because no skill claimed). The regex-fast-path (a skill that dispatches without an LLM call) SHALL NOT emit `voice.intent`. `attrs.scope` records `"scoped"` (per-skill prompt + 1–3 tools) or `"aggregator"` (full skill-union prompt + tools); `attrs.skill` records the owning skill id on the scoped path.
- `orch.tts.confirm` — covers the optimistic confirmation TTS call (Play flow only).
- `orch.resolve` — covers the HTTP call to the resolver (`/play`, `/stop`, or `/resolve`).
- `orch.tts.error` — covers the error-message TTS call when a flow fails.

#### Scenario: Outer recv span wraps every /listen request

- **WHEN** the orchestrator receives `/listen`
- **THEN** an `orch.recv` span is emitted with `dur_ms` equal to the handler's total wall time
- **AND** `attrs` includes the resolved intent kind (e.g., `live_radio`, `programme`, `stop`) when known

#### Scenario: ASR span emitted on every /listen

- **WHEN** the orchestrator handles a `/listen` request
- **THEN** a `voice.asr` span is emitted with `dur_ms` reflecting the gRPC round-trip
- **AND** `attrs.transcript_len` is an integer character count of the returned transcript
- **AND** `attrs` does NOT contain the transcript text or any user audio

#### Scenario: Regex-match span emitted after a successful ASR call

- **WHEN** the `voice.asr` span completes with `ok=true`
- **THEN** a `voice.regex_match` span is emitted next
- **AND** `attrs.matched` is a boolean
- **AND** `attrs.tool` is either a tool name (e.g. `"play_live_radio"`) or the literal `"none"`

#### Scenario: Voice-intent span is suppressed on the regex-fast path

- **WHEN** a skill dispatches without making an LLM call (pure-regex skill)
- **THEN** no `voice.intent` span is emitted for that turn
- **AND** the orchestrator dispatches the matched command directly without calling Ollama

#### Scenario: Voice-intent span emitted on scoped-skill LLM call

- **WHEN** a skill that regex-claimed the turn makes its own scoped LLM call to Ollama (e.g. BBC extracting station from "play radio 4", Spotify extracting artist from "play X on spotify")
- **THEN** a `voice.intent` span is emitted with `dur_ms` reflecting the Ollama round-trip
- **AND** `attrs.scope` is `"scoped"`
- **AND** `attrs.skill` is the owning skill id
- **AND** `attrs.model` records the Ollama model name

#### Scenario: Voice-intent span emitted on aggregator LLM call

- **WHEN** no skill regex-claims the turn and the aggregator (`LlmFallthroughSkill`) calls Ollama with the full skill-union prompt + tools
- **THEN** a `voice.intent` span is emitted with `dur_ms` reflecting the Ollama round-trip
- **AND** `attrs.scope` is `"aggregator"`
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
- **AND** if the configured fallback is `gemma_text` (test opt-in), the subsequent aggregator LLM call emits a `voice.intent` span as on a normal aggregator path
- **AND** if the configured fallback is `error` (production), the orchestrator returns 5xx without emitting any further `voice.*` spans for that turn
