# Orchestrator spans never reach the DuckDB span archive

Status: needs-triage
Priority: medium
Reported: 2026-07-08
Reporter: mazda

## Symptom

The NAS span archive (`/volume1/radiobox-logs/spans`, exported by
`deploy/nas/loki-grafana/span-export/export-spans.sh`) holds only the
bare-JSON `radiobox.span/v1` lines — i.e. satellite (`span.py`) and the
resolver's stderr fallback. **Every Rust orchestrator span is missing**, so
DuckDB analytics can see `wake.capture` / `wake.dispatch` but not
`orch.resolve`, `orch.tts.confirm`, `voice.asr`, `voice.intent`, etc. Full-turn
latency questions ("where did the 4s go between wake and confirmation?")
cannot be answered from the archive; they require manual LogQL against raw
journal lines.

## Root cause

The orchestrator emits spans through `tracing`
(`crates/radiobox-common/src/span.rs`), so the journal line is
ANSI-coloured and prefixed: `<ts> INFO radiobox.span: {json}` — it does not
start with `{`. The exporter's Loki selector is **deliberately** anchored to
reject it:

```
SPAN_SELECTOR='{job="systemd-journal"} |~ `^\{.*radiobox\.span/v1`'
```

The `^\{` anchor exists to exclude two non-archivable line shapes: Ansible
"Invoked with cmd=…" deploy noise, and exactly these tracing-prefixed
orchestrator spans. The script comments call capturing them a "future
enhancement" — this issue is that enhancement.

## Options (for triage)

1. **Emit bare JSON from the orchestrator** — have the span emitter in
   `radiobox-common` write the span line directly to stderr as raw JSON
   (like `satellite/src/span.py`) instead of via `tracing`. Pi-side change +
   redeploy, but zero exporter changes, one consistent on-wire format
   everywhere, and it simplifies every downstream consumer (Loki queries,
   `scripts/latency-waterfall.py`, `/analyse-logs` recipes lose their
   two-format caveat). Preferred if there's no strong reason spans must go
   through `tracing`.
2. **Strip the prefix in the exporter** — second Loki query for
   `|~ "INFO radiobox.span: "` lines, then sed/jq off the ANSI codes and
   prefix before appending to the NDJSON. NAS-only change, no Pi redeploy,
   but bakes the two-format split in permanently and ANSI-stripping in
   POSIX sh is fragile. (Turning off colour — `with_ansi(false)` in the
   orchestrator's subscriber — would help either way and is probably worth
   doing regardless: coloured journal lines hurt every grep.)
3. **Rewrite at the shipper** — an Alloy pipeline stage
   (`config.alloy.j2`) that detects the prefix and re-emits clean JSON to
   Loki. Fixes Loki *and* the archive in one place, but Alloy relabel/regex
   stages are the least-tested surface we have and it mutates what's stored
   in Loki (breaks existing LogQL recipes that expect the prefix).

## Secondary check (same area, may split out)

Resolver spans have **two** emission shapes (`resolver/src/span.ts:63-65`):
bare JSON to stderr when no request logger is present, but **pino-wrapped**
(`{"level":30,"time":…, …span fields…}`) when called with `ctx.log`. The
pino lines still start with `{` and contain `radiobox.span/v1`, so they pass
the selector — but they land in the archive with a different top-level shape
(pino envelope fields, possibly no `ts`). Verify whether DuckDB
`read_ndjson` queries (e.g. `confidence-bands.sql`) silently mis-read or
drop these, and whether the archive currently contains both shapes.

## Acceptance sketch

- A voice turn on the Pi produces archive rows for **all** components
  (satellite, orchestrator, resolver) sharing one `turn_id`.
- `scripts/latency-waterfall.py` fed from the archive shows the full
  wake→confirmation waterfall.
- Ansible deploy-noise lines still excluded (regression: archive contains no
  `Invoked with` rows).
- `.scratch/wake-to-confirmation-latency-observability/` unblocks — its
  aggregate view needs exactly these orchestrator spans.

## Files

- `deploy/nas/loki-grafana/span-export/export-spans.sh` (selector + comments)
- `crates/radiobox-common/src/span.rs` (emitter)
- `crates/radiobox-orchestrator/src/main.rs` (tracing subscriber / ANSI)
- `resolver/src/span.ts` (pino-wrapped shape)
- `deploy/nas/loki-grafana/span-export/confidence-bands.sql` (consumer)
- Related: `.scratch/wake-to-confirmation-latency-observability/`
