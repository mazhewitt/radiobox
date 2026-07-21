# Orchestrator spans emit bare JSON (archive exporter can capture them)

## Why

The Rust orchestrator emitted spans via `tracing`, so journald lines were
ANSI-coloured and prefixed (`<ts> INFO radiobox.span: {json}`). The NAS span
archive exporter's Loki selector is deliberately anchored to `^\{` (to
exclude Ansible deploy noise), so **every orchestrator span was missing from
the DuckDB archive** — full-turn latency questions required manual LogQL.
(`.scratch/span-archive-missing-orchestrator-spans/01`.)

## What changes

- `radiobox-common`'s span emitter writes the `radiobox.span/v1` line
  directly to stderr as raw JSON (like `satellite/src/span.py`), bypassing
  `tracing`. JSON content is unchanged; zero exporter changes.
- Orchestrator tracing subscriber gains `.with_ansi(false)` (coloured
  journal lines hurt every grep).
- Spec strengthened: the span line MUST start with `{` (no prefix/ANSI) —
  the invariant the `^\{` exporter anchor depends on was previously
  unwritten, which is exactly the loophole that caused the bug. Also
  recorded: span emission is not subject to log-level filtering (`RUST_LOG`
  can no longer silence orchestrator spans — deliberate, matches the
  satellite).
- Test plumbing: `test-support` feature + thread-local capture sink in
  `radiobox-common` replaces the tracing-layer capture in unit and
  integration tests (verified absent from release binaries).

## Impact

- Affected spec: `latency-observability` (Span schema v1 requirement)
- Affected code: `crates/radiobox-common/src/span.rs`,
  `crates/radiobox-orchestrator/src/main.rs`, test rewiring in
  `tests/span_propagation.rs` / `tests/voice_intent_spans.rs`;
  comment-only update in `deploy/nas/loki-grafana/span-export/export-spans.sh`.
- Deploy-time acceptance (real Pi turn → archive rows for all components
  sharing one turn_id) remains open in the .scratch issue.
