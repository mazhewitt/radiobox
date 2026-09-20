# Resolver spans reach the archive pino-wrapped and without `ts` — DuckDB time filters drop them

Status: done (implemented 2026-09-20; ships with the next resolver image deploy — the NAS archive gains `ts` on resolver rows from then on; older rows stay `ts`-less and the documented `coalesce` handles them)
Reported: 2026-09-13
Hoisted: from `.scratch/archive/span-archive-missing-orchestrator-spans/01` ("secondary check") at archive time
Reporter: Claude (triage sweep, checked on the NAS)

## What

`resolver/src/span.ts` emits a span two ways: bare JSON to stderr when no
request logger is present, and through pino (`ctx.log`) when one is. The pino
path wraps the span in pino's envelope (`level`, `time` in epoch ms, `pid`,
`hostname`, `reqId`) and **does not include `ts`** — the ISO timestamp every
satellite and orchestrator row carries.

Measured on the NAS, `spans/date=2026-09-12/spans.ndjson`: 46 resolver rows,
**46 pino-wrapped, 0 with `ts`**. Every resolver row in the archive has this
shape; the bare-JSON path never fires in production.

## Why it matters

The recipe queries in `deploy/nas/loki-grafana/README.md` and the skill docs
filter with `WHERE ts::TIMESTAMP >= now() - INTERVAL 7 DAY` (DuckDB
`union_by_name` makes the missing column NULL, and NULL fails the predicate) —
so any per-stage latency or per-turn join silently loses every `resolver.*`
stage. `t_start_unix_ns` is present and correct, so nothing is lost on disk;
only the queries are wrong.

## Fix

Emit `ts` on the pino path too (`span.ts`: put `ts: new Date(start).toISOString()`
into the object handed to `ctx.log.info`, the same value the bare path writes).
Test: the existing span tests in `resolver/tests/` — assert the pino-path
payload carries `ts` equal to the bare-path `ts` for the same span. Optionally
make the archive queries robust to old rows: `coalesce(ts, to_timestamp(time/1000))`.

## Where it lives

- `resolver/src/span.ts:63-65` — the two emission shapes
- `deploy/nas/loki-grafana/README.md`, `.claude/skills/analyse-logs/SKILL.md` — the `ts` queries

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): **done.** Correction to the
  filing: NEITHER path wrote `ts` — `withSpan` hands one object literal to either
  pino or the stderr fallback — so the fix is one line in that literal
  (`ts = new Date(tStartUnixNs/1e6).toISOString()`, span START time like the
  satellite). Tests: two new cases in `resolver/tests/span_propagation.test.ts`
  (real Fastify+pino stream; real `process.stderr.write` spy); RED without the
  line (`expected 'undefined' to be 'string'`), GREEN with it, mutation-checked by
  deleting the line again. `make test-local` EXIT=0; `contracts/` diff empty.
  Docs: `analyse-logs/SKILL.md` per-stage recipe + span-shapes note now use
  `coalesce(ts, to_timestamp(t_start_unix_ns/1e9))` (NOT pino `time/1000`, which
  is absent on satellite/orchestrator rows) and record that orchestrator `ts` is
  emission time while satellite/resolver `ts` is start time; NAS README example
  annotated. `confidence-bands.sql` left as-is: `wake.capture` is satellite-only,
  never affected. Deferred (critic, out of scope): align `span.rs` to start-time
  `ts`; export-spans.sh header still calls resolver spans "bare-JSON".
