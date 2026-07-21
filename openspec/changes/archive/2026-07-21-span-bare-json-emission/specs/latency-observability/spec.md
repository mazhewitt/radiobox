# latency-observability delta

## MODIFIED Requirements

### Requirement: Span schema v1

(Only the serialisation paragraph and scenarios change; the field list is
unchanged.)

Each span object SHALL be serialised as a single line of JSON
(newline-delimited). The span line SHALL carry no prefix: it MUST start with
`{` (no timestamp, level, target, or ANSI decoration before the JSON), so
that prefix-anchored consumers (e.g. the span archive exporter's `^\{`
selector) can distinguish real spans from log lines that merely mention the
schema string. The span line is additionally identifiable by the
`"schema":"radiobox.span/v1"` substring. Span emission SHALL NOT be subject
to the component's log-level filtering (e.g. `RUST_LOG`): spans always land
on the log stream so the archive stays complete regardless of operational
log-verbosity settings.

#### Scenario: Span line starts with the JSON object, unprefixed

- **WHEN** any component emits a span to its log stream
- **THEN** the raw emitted line begins with `{`
- **AND** carries no timestamp/level/target prefix or ANSI escape codes
