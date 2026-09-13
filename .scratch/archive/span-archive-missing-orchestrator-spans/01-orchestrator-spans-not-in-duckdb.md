# Orchestrator spans never reach the DuckDB span archive

Status: done — archive rows verified on the NAS 2026-09-13 (see Comments); residual hoisted; archived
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

## Comments

**2026-07-21 (mazda, triage decision):** Option 1 — emit bare JSON from the
orchestrator. Change the span emitter in `crates/radiobox-common/src/span.rs`
to write the span line directly to stderr as raw JSON (like
`satellite/src/span.py`), bypassing `tracing`. One consistent on-wire format
everywhere; zero exporter changes. While in there, set `with_ansi(false)` on
the orchestrator's tracing subscriber (worth doing regardless — coloured
journal lines hurt every grep). Offline test surface: assert the emitted line
starts with `{` and parses as `radiobox.span/v1`. The acceptance sketch's
archive-row check (real Pi turn → NAS DuckDB) remains a human/deploy-time
verification after the code lands. The secondary pino-wrapped resolver-span
check stays open — split it out if the archive shows both shapes.

**2026-07-21 (scratch-loop iteration 2):** Implemented per the recorded
decision — `emit_span` now writes the `radiobox.span/v1` line to stderr as
bare JSON via a pure `span_line()` helper (no `tracing`), and the
orchestrator subscriber runs `.with_ansi(false)`. TDD:
`span_line_is_bare_json_no_tracing_prefix` red→green. Implementer:
qwen-implementer (2 rounds; supervisor fixed one lifetime error and rewired
the two downstream integration-test files `span_propagation.rs` /
`voice_intent_spans.rs` that captured spans via tracing). Tests: 1228
passed / 0 failed across radiobox-common + radiobox-orchestrator;
`make test-local` green. Critic review "ship with caveats" — all three
should-address items done: latency-observability spec now mandates the
no-prefix (`^\{`) invariant + unfiltered emission (change
`2026-07-21-span-bare-json-emission`), and the stale exporter comment in
`export-spans.sh` was corrected (comment-only, selector untouched).

Deliberate behaviour change (now spec'd): orchestrator spans are no longer
silenceable via RUST_LOG — they bypass the tracing EnvFilter entirely,
matching satellite span.py. The old Ansible note "RUST_LOG=info so emitted
spans land in the logs" is obsolete for spans.

Still open before close:
- Deploy-time acceptance: next deploy + real Pi voice turn should produce
  archive rows for satellite + orchestrator + resolver sharing one turn_id
  (check via export-spans / DuckDB; regression: no "Invoked with" rows).
- Secondary check (may split out): pino-wrapped resolver span shape in the
  archive (`resolver/src/span.ts:63-65`).

**2026-09-13 (Claude, triage sweep):** Acceptance verified against the NAS archive
(`/volume1/docker/radiobox-logs/spans/date=2026-09-12/spans.ndjson`): 333 rows =
**168 orchestrator** (`orch.recv`, `voice.asr`, `voice.intent`,
`orch.tts.confirm`, `orch.catalog_probe`, `orch.resolve`, …) + 116 satellite
(`wake.*`) + 46 resolver, sharing turn_ids across all three components (e.g.
`e4cb8c1c-…` appears in `wake.capture`, `orch.recv` and `resolver.tier1`).
Zero `Invoked with` rows. Emission and archival are both live.

The secondary check is a real defect and is hoisted to
`.scratch/span-archive-resolver-rows-lack-ts/`: **every** resolver row in the
archive is pino-wrapped (`{"level":30,"time":…}`) and **none carries `ts`**
(46/46 on 2026-09-12), so any DuckDB query that filters on `ts` silently drops
the resolver.
