# Capability: Latency Observability

## Purpose

Provide structured, per-turn latency telemetry across the voice→audio pipeline without requiring any external infrastructure. Each component emits machine-readable span lines on its existing log stream, joined by a propagated `turn_id`, so that an offline collector script can reconstruct per-turn waterfalls and aggregate percentile summaries from raw logs.
## Requirements
### Requirement: Turn ID propagation

The system SHALL generate a single `turn_id` (UUID v4) per user voice utterance and propagate it across every cross-component HTTP call in the voice→audio pipeline via the `X-Radiobox-Turn` request header.

The satellite SHALL generate the `turn_id` at wake-word detection. Every receiving component SHALL read `X-Radiobox-Turn` from inbound requests and forward it on outbound HTTP calls made while handling that request. If a receiving component finds the header absent, it SHALL generate its own UUID v4 and tag subsequent spans with `attrs.turn_id_origin = "self"` so the missing-header case is observable.

#### Scenario: Satellite generates and forwards turn_id

- **WHEN** the satellite detects the wake word and POSTs to the orchestrator's `/listen`
- **THEN** the request carries an `X-Radiobox-Turn` header containing a fresh UUID v4
- **AND** the satellite emits spans tagged with that same `turn_id`

#### Scenario: Orchestrator inherits turn_id and forwards downstream

- **WHEN** the orchestrator receives `/listen` with `X-Radiobox-Turn: <uuid>`
- **THEN** every outbound HTTP call it makes (resolver `/play`, resolver `/stop`, resolver `/resolve`, Piper TTS) carries the same `X-Radiobox-Turn: <uuid>` header
- **AND** every span the orchestrator emits while handling that request uses the same `turn_id`

#### Scenario: Resolver inherits turn_id from orchestrator

- **WHEN** the resolver receives `/play`, `/stop`, or `/resolve` with `X-Radiobox-Turn: <uuid>`
- **THEN** every span the resolver emits while handling that request uses the same `turn_id`

#### Scenario: Missing header is tolerated, not rejected

- **WHEN** any component receives a request without `X-Radiobox-Turn`
- **THEN** the component SHALL accept the request normally
- **AND** generate a fresh UUID v4 for use as the `turn_id` for that request
- **AND** include `turn_id_origin = "self"` in the `attrs` field of every span emitted for that request

### Requirement: Span schema v1

Each component SHALL emit one structured JSON span object per measured stage on its existing log stream. Each span object MUST conform to the `radiobox.span/v1` schema and contain the following fields:

- `schema`: string, exactly `"radiobox.span/v1"`
- `turn_id`: string, UUID v4
- `component`: string, one of `"satellite"`, `"orchestrator"`, `"resolver"`
- `stage`: string, one of the named stages defined by this spec
- `t_start_unix_ns`: integer, wall-clock nanoseconds since the Unix epoch when the stage began
- `dur_ms`: integer, milliseconds elapsed measured from the component's monotonic clock
- `ok`: boolean, whether the stage completed successfully
- `attrs`: object, flat map of bounded scalars (string, number, boolean) — MUST NOT contain user audio, transcripts, or other free user text

Each span object SHALL be serialised as a single line of JSON (newline-delimited). The span line SHALL carry no prefix: it MUST start with `{` (no timestamp, level, target, or ANSI decoration before the JSON), so that prefix-anchored consumers (e.g. the span archive exporter's `^\{` selector) can distinguish real spans from log lines that merely mention the schema string. The span line is additionally identifiable by the `"schema":"radiobox.span/v1"` substring. Span emission SHALL NOT be subject to the component's log-level filtering (e.g. `RUST_LOG`): spans always land on the log stream so the archive stays complete regardless of operational log-verbosity settings.

#### Scenario: Span line is parseable JSON

- **WHEN** any component emits a span
- **THEN** the line contains a JSON object that parses successfully
- **AND** all required fields are present with the documented types
- **AND** `schema` equals `"radiobox.span/v1"`

#### Scenario: Span line starts with the JSON object, unprefixed

- **WHEN** any component emits a span to its log stream
- **THEN** the raw emitted line begins with `{`
- **AND** carries no timestamp/level/target prefix or ANSI escape codes

#### Scenario: attrs contains only bounded scalars

- **WHEN** a component emits a span with `attrs`
- **THEN** every value in `attrs` SHALL be a string, number, or boolean
- **AND** no value SHALL contain raw audio bytes, base64 audio, or the user's spoken transcript

#### Scenario: dur_ms uses monotonic clock

- **WHEN** a component measures stage duration
- **THEN** `dur_ms` SHALL be derived from the component's monotonic clock (Rust `Instant`, Python `time.monotonic`, Node `performance.now`)
- **AND** SHALL NOT be derived from wall-clock subtraction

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

### Requirement: Orchestrator stages

The orchestrator component SHALL emit spans for the following stages while handling a `/listen` request:

- `orch.recv` — outer span covering the entire `/listen` handler.
- `voice.asr` — covers the gRPC `Transcribe` call to the Mac Studio ASR server, INCLUDING the one retry the orchestrator issues on a deadline miss (see the `speech-understanding` capability). Emitted on every `/listen`. The span's top-level `dur_ms` reflects the gRPC round-trip; on a retried turn it therefore covers BOTH attempts summed, not one, which is why a retried turn can exceed `RADIOBOX_ASR_TIMEOUT_MS` without the span being anomalous. `attrs.transcript_len` is an integer character count of the returned transcript. `attrs.url` and `attrs.timeout_ms` record the configured endpoint and per-attempt budget. When and only when a retry was issued, `attrs.retried` is `true` and `attrs.retry_first_attempt_ms` is the failed first attempt's wall-clock duration — so subtracting it recovers the successful attempt's own latency, and counting the attribute answers "how often does the deadline get missed?" without a separate exercise. `attrs` MUST NOT contain the transcript text itself (per the bounded-scalars rule).
- `voice.regex_match` — covers the regex pre-parser run on the ASR transcript. Emitted on every `/listen` after a successful `voice.asr`. `attrs.matched` is a boolean; `attrs.tool` is the matched tool name (string) or the literal `"none"` if no pattern matched.
- `orch.catalog_probe` — covers the catalog-match probe to the resolver (`GET /catalog/match`) issued on the claim→picker seam. Emitted only for utterances shaped like a play command that no skill claimed; every other turn issues no probe and emits no span. `attrs.outcome` records `"routed"` (a match at or above the routing threshold), `"below_threshold"` (a real match that did not clear it), or `"miss_or_error"` (no match, or any failure — the client collapses resolver-down, timeout and unparseable responses into a miss by design); `attrs.score` carries the match score for both match outcomes. A below-threshold match is deliberately distinguished from no match: its score is the evidence the threshold would be retuned from. The probe is bounded by a client-side timeout, so this span also bounds the latency it can add to a turn that goes on to reach the picker.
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
- **AND** the probe's contribution to turn latency is visible in the waterfall rather than hidden in the gap before `voice.intent`

#### Scenario: A turn that issues no probe emits no probe span

- **WHEN** an utterance is claimed in the claim phase, or is not shaped like a play command
- **THEN** no `orch.catalog_probe` span is emitted

### Requirement: Resolver stages

The resolver component SHALL emit spans for the following stages while handling a `/play`, `/stop`, `/seek` or `/resolve` request, or while keeping a live stream playing:

- `resolver.tier1` — RSS attempt.
- `resolver.tier2` — BBC API attempt.
- `resolver.tier3` — Playwright browser attempt.
- `resolver.mpv.first_playing` — interval from mpv launch to first observed `playback-time` advance (≥ 0.5 s within a 5 s outer timeout). On timeout the span emits `ok: false` with `attrs.reason: "no_playback_time_advance"`.
- `resolver.mpv.respawn` — emitted whenever the playback watchdog kills and respawns mpv on a stalled live-radio HLS stream, or surfaces a repeat-stall failure as `error` once the retry ceiling is reached. Carries `attrs.reason` (`"stall"`; `"exited"`, `"ended"`, `"failed_to_start"` or `"respawn_failed"` for a backoff respawn after the previous attempt's mpv exited, reached end of stream, failed to start, or failed to respawn; or `"playback_stalled_repeatedly"`), `attrs.stall_ms`, `attrs.last_playback_time`, `attrs.consecutive`, `attrs.url_tier`, and (for live-radio) `attrs.station`; the `"playback_stalled_repeatedly"` span additionally carries `attrs.attempts`, the number of respawns made in the stall episode.
- `resolver.mpv.master_to_shim_seek` — a user rewind (`/seek`) on live radio that replaces the master stream with the rewind shim. Carries `attrs.reason` (`"master_to_shim_seek"`), `attrs.url_tier`, `attrs.station_id` and `attrs.position_s`.
- `resolver.mpv.shim_to_live_swap` — the return from the rewind shim (or from a master stream that fell behind live after a pause) to the live master stream, whether the user asked for it or the resolver did it on its own. Carries `attrs.reason`, `attrs.url_tier` and, when known, `attrs.station_id`; a swap from a master behind live also carries `attrs.from` (`"master_behind_live"`) and `attrs.behind_live_s`.

For each tier span, `attrs.outcome` SHALL be one of `"win"` (this tier produced the result), `"miss"` (tried but did not produce a result), or `"skip"` (not attempted, e.g., because a higher-priority tier already won).

A `resolver.tier1` span with `attrs.outcome = "miss"` SHALL additionally carry `attrs.miss_reason`, a bounded string naming the cause: one of `"fetch_failed"` (no response arrived on either attempt), `"not_found"` (HTTP 404 — the feed does not exist), `"http_error"` (any other non-2xx, after the 5xx retry), `"body_read_failed"` (headers arrived but the body did not), `"parse_failed"` (the body is not parseable XML), `"empty_feed"` (parsed, zero `<item>` elements), `"no_enclosure"` (the newest item carries no playable URL), or `"unknown"` (the failure was not a typed resolver error).

There is deliberately no `"timeout"` value. The Tier 1 fetch sets no deadline of its own, so a timeout reaches the resolver as an ordinary transport error and cannot be distinguished from a refused connection at that layer; what separates them is the span's `dur_ms` together with which side of the response headers failed — `"fetch_failed"` (nothing arrived) versus `"body_read_failed"` (headers did). A `"timeout"` value SHALL only be introduced alongside an explicit deadline that produces it.

#### Scenario: Tier 1 miss names its cause

- **WHEN** a Tier 1 RSS resolution fails for any reason
- **THEN** the `resolver.tier1` span records `attrs.outcome = "miss"` with `attrs.miss_reason` set to the bounded value identifying the cause
- **AND** a transient failure that succeeds on the bounded retry produces `attrs.outcome = "win"` and no `miss_reason`, so the attribute counts genuine turn failures rather than blips

#### Scenario: Tier spans emitted with outcome

- **WHEN** the resolver handles a content-resolution request
- **THEN** spans `resolver.tier1`, `resolver.tier2`, `resolver.tier3` are emitted as appropriate
- **AND** each span's `attrs.outcome` is `"win"`, `"miss"`, or `"skip"`
- **AND** exactly one tier span per request has `attrs.outcome = "win"` on a successful resolution

#### Scenario: VPN-required tier is skipped without VPN

- **WHEN** the VPN is not connected to a UK exit and the resolver attempts an on-demand search request (`audio_search`)
- **THEN** `resolver.tier1`, `resolver.tier2` and `resolver.tier3` spans are each emitted with `attrs.outcome = "skip"` and `attrs.skip_reason = "vpn_unavailable"`
- **AND** the request fails with the same `vpn_unavailable` (503) error
- **AND** a request for a tier1 (RSS) candidate does not need the VPN: `resolver.tier1` is attempted normally and `resolver.tier2` / `resolver.tier3` skip with `attrs.skip_reason = "tier1_path"`

#### Scenario: First-playing span captures playback start latency

- **WHEN** mpv is launched for a successful resolution
- **THEN** a `resolver.mpv.first_playing` span is emitted
- **AND** `dur_ms` reflects the interval from mpv spawn to observed `playing` state
- **AND** `ok` is false if the playback-start poll loop times out

#### Scenario: Respawn span captures watchdog recovery

- **WHEN** the resolver's playback watchdog kills mpv and respawns it on the same `ContentRef.url` after a mid-stream stall
- **THEN** a `resolver.mpv.respawn` span is emitted with `attrs.reason: "stall"` and `attrs.stall_ms` reflecting the wall-clock time since the last advancing `playback-time`
- **AND** `attrs.consecutive` reflects this respawn's position in the current stall episode (1 for the first respawn, incremented on each further respawn while the stall persists; reset when playback advances, the user stops, seeks (`/seek`) or issues a fresh `/play`; a pause does not reset it, and neither does a stream swap the resolver makes on its own)

#### Scenario: Repeat-stall span surfaces as error rather than respawn

- **WHEN** the watchdog detects a stall and 10 minutes have passed since the first stall of the current stall episode
- **THEN** the resolver does NOT spawn another mpv process
- **AND** emits a `resolver.mpv.respawn` span with `attrs.reason: "playback_stalled_repeatedly"`, `attrs.consecutive >= 2` and `attrs.attempts` set to the number of respawns made in the episode
- **AND** transitions `/state` into `error` so the orchestrator can surface the failure

#### Scenario: Backoff respawns each emit a span

- **WHEN** a stream stays stalled after a watchdog respawn
- **THEN** each further respawn, spaced by the 5 s / 10 s / 20 s / 30 s / every-30 s backoff, emits its own `resolver.mpv.respawn` span with `attrs.reason: "stall"` and `attrs.consecutive` one higher than the previous span
- **AND** a stall of the "playing but no `playback-time` for 10 s" kind emits the same span, with `attrs.stall_ms` measured from entering `playing`
- **AND** a respawn booked because the previous attempt's mpv exited, reached end of stream, failed to start, or failed to respawn emits the span with `attrs.reason` `"exited"`, `"ended"`, `"failed_to_start"` or `"respawn_failed"` respectively, `attrs.stall_ms` measured from the first stall of the episode, and `attrs.consecutive` one higher than the previous span

### Requirement: Offline collector and waterfall report

The repository SHALL provide an offline collector script at `scripts/latency-waterfall.py` that reads JSON span lines from one or more sources, joins them by `turn_id`, and produces:

- A per-turn ASCII waterfall view showing each stage as a horizontal bar with name and duration.
- A summary table over the input window showing, per stage: count, p50 (ms), p95 (ms), success rate.
- A line for the two derived headline numbers per turn: `wake → confirmation TTS audible` and `wake → first audio byte`.

The collector SHALL accept input via file paths or stdin, SHALL ignore non-span log lines without error, and SHALL use only Python's standard library (no third-party dependencies).

#### Scenario: Collector parses mixed log streams

- **WHEN** the collector is given an input stream containing both `radiobox.span/v1` JSON lines and unrelated log lines
- **THEN** the collector successfully extracts the span lines and ignores the rest
- **AND** does not raise an error on malformed or non-JSON lines

#### Scenario: Collector renders per-turn waterfall

- **WHEN** the collector is given spans for at least one complete turn
- **THEN** it prints a waterfall view labelled with the `turn_id` and each stage name
- **AND** total derived `wake → first audio byte` is shown for that turn

#### Scenario: Collector reports per-stage percentiles

- **WHEN** the collector is given spans for multiple turns
- **THEN** it prints a summary table with one row per stage showing count, p50, p95, and success rate
- **AND** percentiles are computed in milliseconds

### Requirement: Test coverage for header propagation and span emission

Each component SHALL include at least one automated test that verifies:

- The component reads `X-Radiobox-Turn` from inbound requests and uses that value in emitted spans.
- The component forwards `X-Radiobox-Turn` on every outbound HTTP call it makes while handling a request.
- At least one stage span is emitted with the documented schema fields populated.

#### Scenario: Satellite test asserts outbound header present

- **WHEN** the satellite test simulates a wake-word event with a stub orchestrator
- **THEN** the test asserts the outbound POST to `/listen` carries an `X-Radiobox-Turn` header
- **AND** asserts at least one span line was emitted matching `radiobox.span/v1`

#### Scenario: Orchestrator test asserts header inheritance and forwarding

- **WHEN** the orchestrator test sends `/listen` with a fixed `X-Radiobox-Turn` value to a handler with stubbed downstreams
- **THEN** the stub resolver and stub TTS receive `X-Radiobox-Turn` with the same value
- **AND** emitted orchestrator spans use that same `turn_id`

#### Scenario: Resolver test asserts inbound header is honoured

- **WHEN** the resolver test sends `/play` with a fixed `X-Radiobox-Turn` value
- **THEN** emitted resolver spans use that same `turn_id`

### Requirement: Tier 2 and Tier 3 extensibility

The `radiobox.span/v1` schema and `X-Radiobox-Turn` propagation SHALL be the integration contract such that future Tier 2 (Prometheus) and Tier 3 (OpenTelemetry) implementations can be introduced without modifying instrumented components.

Specifically:

- A Tier 2 Prometheus exporter MUST be able to derive `radiobox_stage_duration_ms` histograms keyed by `component`, `stage`, and `ok` purely by reading the same span lines emitted by Tier 1.
- A Tier 3 OpenTelemetry tracer MUST be able to use `turn_id` as the OTel `trace_id` and `stage` as the OTel span name without redefining stage names or adding fields to inbound HTTP requests.

#### Scenario: Schema fields cover Prometheus exporter needs

- **WHEN** the Tier 2 design is reviewed against a Tier 1 span line
- **THEN** the line contains all fields needed to construct a `radiobox_stage_duration_ms_bucket{component, stage, ok}` histogram observation
- **AND** no additional component-side instrumentation is required

#### Scenario: turn_id maps cleanly to OTel trace_id

- **WHEN** the Tier 3 design is reviewed against the Tier 1 contract
- **THEN** `turn_id` (UUID v4) is convertible to a valid 128-bit OTel `trace_id`
- **AND** stage names from this spec are usable verbatim as OTel span names

### Requirement: orch.recv outcome on a successful turn is reserved for terminal non-command classifications

`orch.recv.attrs.outcome` on a span with `ok=false` records the failure kind. On a span with `ok=true` the attribute SHALL be absent for every ordinary successful turn; it MAY be present only with a value from a closed set of terminal non-command classifications, currently exactly `"courtesy"` (a bare courtesy phrase recognised before routing). Consumers that treat "an `outcome` attribute is present" as a failure signal SHALL check the value against that set first.

#### Scenario: A courtesy turn stamps outcome=courtesy on a successful recv span

- **WHEN** a turn is recognised as a bare courtesy phrase
- **THEN** its `orch.recv` span has `ok=true` and `attrs.outcome = "courtesy"`
- **AND** no `orch.tts.error` span is emitted for the turn

#### Scenario: An ordinary successful turn carries no outcome

- **WHEN** a turn is routed to a skill and completes successfully
- **THEN** its `orch.recv` span has `ok=true` and no `outcome` attribute

