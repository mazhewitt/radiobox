# latency-observability spec delta: turn-less satellite spans

## MODIFIED Requirements

### Requirement: Span schema v1

Each component SHALL emit one structured JSON span object per measured stage on its existing log stream. Each span object MUST conform to the `radiobox.span/v1` schema and contain the following fields:

- `schema`: string, exactly `"radiobox.span/v1"`
- `turn_id`: string, UUID v4. Exception: a **turn-less** span SHALL carry the empty string `""`. A turn-less span is a span whose stage a capability requirement explicitly names as turn-less. Today that is only the satellite's `wake.near_miss` (wake-word-loop, "Sub-threshold detector near-misses are logged without starting a turn"). A turn-less span SHALL NOT take a fresh UUID, because turn-audit would count it as an orphan turn_id, and SHALL NOT inherit the turn_id of an earlier turn.
- `component`: string, one of `"satellite"`, `"orchestrator"`, `"resolver"`
- `stage`: string, one of the named stages defined by this spec, or by the capability requirement that introduces it (e.g. `wake.verifier_rejected`, `wake.near_miss` in wake-word-loop)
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

#### Scenario: Turn-less span carries an empty turn_id

- **WHEN** the satellite emits a `wake.near_miss` span, including just after a completed wake turn
- **THEN** its `turn_id` is `""`, not a fresh UUID and not the earlier turn's id
- **AND** turn-audit does not count it as a turn or as an orphan span turn_id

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
