# Tasks

## 1. Implementation

- [x] 1.1 Split `span_line()` (pure) from `emit_span` (writes raw stderr);
      TDD: `span_line_is_bare_json_no_tracing_prefix` red then green
- [x] 1.2 `.with_ansi(false)` on the orchestrator subscriber
- [x] 1.3 Rewire unit + integration span tests to the `test-support`
      capture sink; all assertions preserved
- [x] 1.4 `cargo test -p radiobox-common -p radiobox-orchestrator` green
      (1228 passed); `make test-local` green

## 2. Spec

- [x] 2.1 Delta for `latency-observability`: no-prefix invariant + unfiltered
      emission; new scenario "Span line starts with the JSON object"
- [x] 2.2 Sync delta into `openspec/specs/latency-observability/spec.md`
- [x] 2.3 Update stale exporter comment in
      `deploy/nas/loki-grafana/span-export/export-spans.sh`

## 3. Deferred (tracked in the .scratch issue)

- [ ] 3.1 Deploy-time acceptance: real Pi voice turn produces archive rows
      for satellite + orchestrator + resolver sharing one turn_id
- [ ] 3.2 Secondary check: pino-wrapped resolver span shape in the archive
