## MODIFIED Requirements

### Requirement: Orchestrator stages

The orchestrator component SHALL emit spans for the following stages while handling a `/listen` request:

- `orch.recv` — outer span covering the entire `/listen` handler.
- `voice.asr` — covers the gRPC `Transcribe` call to the Mac Studio ASR server, INCLUDING the one retry the orchestrator issues on a deadline miss (see the `speech-understanding` capability). Emitted on every `/listen`. The span's top-level `dur_ms` reflects the gRPC round-trip; on a retried turn it therefore covers BOTH attempts summed, not one, which is why a retried turn can exceed `RADIOBOX_ASR_TIMEOUT_MS` without the span being anomalous. `attrs.transcript_len` is an integer character count of the returned transcript. `attrs.url` and `attrs.timeout_ms` record the configured endpoint and per-attempt budget. When and only when a retry was issued, `attrs.retried` is `true` and `attrs.retry_first_attempt_ms` is the failed first attempt's wall-clock duration — so subtracting it recovers the successful attempt's own latency, and counting the attribute answers "how often does the deadline get missed?" without a separate exercise. `attrs` MUST NOT contain the transcript text itself (per the bounded-scalars rule).
- `voice.regex_match` — covers the regex pre-parser run on the ASR transcript. Emitted on every `/listen` after a successful `voice.asr`. `attrs.matched` is a boolean; `attrs.tool` is the matched tool name (string) or the literal `"none"` if no pattern matched.
- `orch.catalog_probe` — covers the catalog-match probe to the resolver (`GET /catalog/match`) issued on the claim→picker seam. Emitted only for utterances shaped like a play command that no skill claimed; every other turn issues no probe and emits no span. `attrs.outcome` records `"routed"` (a match at or above the routing threshold), `"below_threshold"` (a real match that did not clear it), or `"miss_or_error"` (no match, or any failure — the client collapses resolver-down, timeout and unparseable responses into a miss by design); `attrs.score` carries the match score for both match outcomes, and `attrs.source` names the corpus the match came from (`"directory"` or `"programmes_index"`; absent only when an older resolver omits it). A below-threshold match is deliberately distinguished from no match: its score is the evidence the threshold would be retuned from. The probe is bounded by a client-side timeout, so this span also bounds the latency it can add to a turn that goes on to reach the picker.
- `voice.intent` — covers a call to Ollama returning a tool call. Emitted on any path that reaches `ollama::chat` — i.e. when a skill makes a scoped LLM call (after its regex claim) OR when the aggregator runs (because no skill claimed). The regex-fast-path (a skill that dispatches without an LLM call) SHALL NOT emit `voice.intent`. `attrs.scope` records `"scoped"` (per-skill prompt + 1–3 tools) or `"aggregator"` (full skill-union prompt + tools); `attrs.skill` records the owning skill id on the scoped path.
- `orch.tts.confirm` — covers the optimistic confirmation TTS call (Play flow only).
- `orch.resolve` — covers the HTTP call to the resolver (`/play`, `/stop`, or `/resolve`).
- `orch.tts.error` — covers the error-message TTS call when a flow fails.

#### Scenario: Outer recv span wraps every /listen request

- **WHEN** the orchestrator receives `/listen`
- **THEN** an `orch.recv` span is emitted with `dur_ms` equal to the handler's total wall time
- **AND** once the turn has been routed, `attrs.route_path` records how it was routed (`claimed`, `index_probed`, `picker_routed`, or `aggregator_fallthrough`)
- **AND** when the routed skill handles the turn successfully, `attrs.skill` records the owning skill id (e.g. `bbc`, `playback-control`) and `attrs.via` records how that skill dispatched it (`regex`, `llm`, or `none`)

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

- **WHEN** the orchestrator executes the optimistic Play flow (a live station)
- **THEN** an `orch.tts.confirm` span is emitted for the same turn as `orch.resolve`, its interval overlapping the resolver call because the confirmation runs concurrently with resolver `/play` (per the `spoken-response` capability)
- **AND** `dur_ms` reflects the whole confirmation dispatch: the satellite canned-WAV request when the phrase has a canned WAV, otherwise (or on canned fallback) the Piper round-trip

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

- **WHEN** the gRPC `Transcribe` call fails (timeout, connection refused, server-side error), and the retry — if the failure was a deadline miss — also failed
- **THEN** the `voice.asr` span is emitted with `ok=false` and `attrs.error_kind` set to a bounded string (one of `"timeout"`, `"unavailable"`, `"server_error"`, `"invalid_response"`)
- **AND** a deadline miss reports `"timeout"` whichever side of the RPC enforced it, so the two faces of one physical timeout aggregate together rather than splitting across `"timeout"` and `"server_error"`
- **AND** `attrs.error` carries the full error string for reading a single turn; `attrs.error_kind` is the aggregatable form
- **AND** the orchestrator falls back per `RADIOBOX_ASR_FALLBACK`
- **AND** if the configured fallback is `gemma_text` (test opt-in), the subsequent aggregator LLM call emits a `voice.intent` span as on a normal aggregator path
- **AND** if the configured fallback is `error` (production), the orchestrator returns 5xx without emitting any further `voice.*` spans for that turn

#### Scenario: A probed play turn emits the catalog-probe span

- **WHEN** a play-shaped utterance reaches the claim→picker seam without having been claimed
- **THEN** an `orch.catalog_probe` span is emitted with `attrs.outcome` of `"routed"`, `"below_threshold"` or `"miss_or_error"`
- **AND** `attrs.score` carries the match score whenever the probe returned a match, including one below the threshold
- **AND** `attrs.source` names the corpus of any match the probe returned
- **AND** the probe's contribution to turn latency is visible in the waterfall rather than hidden in the gap before `voice.intent`

#### Scenario: A turn that issues no probe emits no probe span

- **WHEN** an utterance is claimed in the claim phase, is not shaped like a play command, or is a bare episode-stepping phrase
- **THEN** no `orch.catalog_probe` span is emitted
