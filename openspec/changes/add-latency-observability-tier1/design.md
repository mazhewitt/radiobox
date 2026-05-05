## Context

The voice→audio pipeline crosses three components implemented in three languages:

- **Satellite** (`satellite/`, Python): OpenWakeWord on Pi, captures WAV, POSTs to orchestrator. Plain `logging` to stdout.
- **Orchestrator** (`crates/radiobox-orchestrator`, Rust): receives `/listen`, calls Ollama for intent, calls resolver, calls Piper for TTS. Already uses `tracing` + `tracing_subscriber::fmt()` to stderr.
- **Resolver** (`resolver/`, TypeScript on Fastify): tier-1 RSS, tier-2 BBC API, tier-3 Playwright browser. Already uses Fastify's pino logger emitting JSON to stdout.

Three flow shapes are documented in `design/sequence-diagrams.md`:

1. **Optimistic Play** (live station): TTS confirmation *before* resolver — `wake → confirmation TTS audible` is the headline number.
2. **Deferred Programme**: resolver first, then TTS — `wake → first audio byte` is the headline number; resolver tier choice dominates.
3. **Stop**: resolver first, TTS only on success — short and uniform.

Existing local timers (`Instant::now`, `time.monotonic`, `Date.now`) measure stage durations within a single component but never join up. There is no correlation ID. The resolver uses `request_id` internally for the mpv WebSocket protocol — that is not an end-to-end ID.

This is a **single-user dev/home setup**. There is no production observability infrastructure, no Prometheus, no log shipping. Optimising for "stand up a Jaeger collector" would be premature. Optimising for "answer where did the time go on this turn" with the cheapest possible mechanism is the goal — provided the schema is stable enough that Tier 2 and Tier 3 can be swapped in without re-instrumenting.

## Goals / Non-Goals

**Goals:**

- End-to-end visibility: a single `turn_id` joins satellite → orchestrator → resolver → TTS for one user utterance.
- Per-stage durations for every named stage in `design/sequence-diagrams.md`, including failure paths.
- Headline numbers extractable per turn: `wake → confirmation TTS audible`, `wake → first audio byte`, `wake → error TTS`.
- Rolling p50 / p95 per stage from a recent window of turns, plus a per-turn ASCII waterfall for ad-hoc debugging.
- Schema stable enough to be the contract for Tier 2 (Prometheus) and Tier 3 (OpenTelemetry) without re-instrumenting components.
- TDD coverage in each component: header propagation + at least one span emission test.

**Non-Goals:**

- Real-time dashboards, historical retention, alerting — those are Tier 2.
- Distributed-trace UI, span parent/child trees, sampling — those are Tier 3.
- Cross-machine clock synchronisation correction. We assume Pi/Mac Studio/VM clocks are within ~tens of milliseconds via NTP. Stage durations are measured *within* a component using its own monotonic clock; only the absolute `t_start_unix_ns` field is comparable across machines, and only loosely.
- Instrumenting Ollama, Piper, or mpv internals. We measure the orchestrator/resolver wall-clock around them; deeper splits are future work.
- Network-shipped logs. Tier 1 reads logs from disk/journald with whatever copy mechanism the user has (rsync, journalctl, container logs).
- Privacy redaction beyond "do not put audio bytes or transcripts in spans". Span `attrs` are bounded scalars only.

## Decisions

### Decision 1: `turn_id` is a UUID v4 generated at the satellite

We need a globally-unique correlation ID per user utterance.

- **Chosen**: UUID v4 generated at wake-detect in the satellite. Propagated via `X-Radiobox-Turn` HTTP header on every cross-component call.
- **Alternative — orchestrator generates**: simpler (one less component touches the schema) but loses the satellite's `wake.capture` and `wake.dispatch` stages from the joined trace.
- **Alternative — incrementing integer**: collides if multiple wakes happen close together; UUID is free and avoids the question.
- **Fallback rule**: every receiving component must tolerate a missing header by generating its own UUID and logging `turn_id_origin: "self"` so we can spot when propagation breaks. This makes the change deployable in pieces without lockstep upgrades.

### Decision 2: Span schema is the contract

The schema is the integration point between Tier 1, 2, and 3:

```json
{
  "ts": "2026-05-05T14:32:01.123456789Z",
  "schema": "radiobox.span/v1",
  "turn_id": "550e8400-e29b-41d4-a716-446655440000",
  "component": "orchestrator",
  "stage": "voice.intent",
  "t_start_unix_ns": 1746456721123456789,
  "dur_ms": 842,
  "ok": true,
  "attrs": { "model": "llama3.2", "intent": "live_radio" }
}
```

- One JSON object per stage, one line per object (newline-delimited).
- `schema` field allows future versions to coexist.
- `attrs` is a flat map of bounded scalars (string, number, bool). No PII, no audio, no transcripts. Free-text utterances are explicitly excluded.
- Emitted to the component's existing log stream (orchestrator stderr, resolver stdout, satellite stderr) — no new sinks.
- Each component prefixes with whatever its existing logger does; the collector parses by detecting `"schema":"radiobox.span/v1"` substring then JSON-decoding.

**Why this format works for all three tiers:**

- Tier 1: collector script greps and joins.
- Tier 2: a Prometheus exporter tails the same lines and emits `radiobox_stage_duration_ms_bucket{component, stage, ok}` histograms.
- Tier 3: replace the emit helper with an OpenTelemetry SDK call where `turn_id` becomes `trace_id` (truncated to 128 bits) and `stage` becomes the span name. The schema is a strict subset of OTel span fields so nothing is lost.

### Decision 3: Three thin emit helpers, one per language

A shared library across three runtimes is overkill. Each component gets a small helper:

- `crates/radiobox-common/src/span.rs` — `Span::start(stage)` returns a guard whose `Drop` (or explicit `.end(ok, attrs)`) writes a JSON line via `tracing::info!(target: "span", ...)`. Used by both `radiobox-orchestrator` and the voice crate.
- `satellite/src/span.py` — `with span("wake.capture"): ...` context manager that prints JSON to stderr at exit.
- `resolver/src/span.ts` — `await withSpan("resolver.tier2", attrs, async () => ...)` helper that logs JSON via Fastify's logger at `child` level.

All three helpers must:
- Read `X-Radiobox-Turn` from the inbound request and stash on a per-request context (Rust: `tracing::Span` field; Python: `contextvars`; TS: AsyncLocalStorage).
- Generate a UUID if missing and tag `turn_id_origin: "self"`.
- Forward `X-Radiobox-Turn` on every outbound HTTP call.
- Use the component's monotonic clock for `dur_ms` and wall clock only for `t_start_unix_ns`.

### Decision 4: Stage list is fixed by sequence diagrams

Tying stage names to `design/sequence-diagrams.md` keeps measurement aligned with the user-visible flow shapes. The fixed set:

| Component    | Stage                       | What it spans                                                              |
|--------------|-----------------------------|----------------------------------------------------------------------------|
| satellite    | `wake.capture`              | wake-word fire → end of audio capture buffer                               |
| satellite    | `wake.dispatch`             | start of HTTP POST → response received                                     |
| orchestrator | `orch.recv`                 | request received → handler returns (envelopes the whole turn server-side)  |
| orchestrator | `voice.intent`              | call to Ollama → ResolvedPlayable returned                                 |
| orchestrator | `orch.tts.confirm`          | Piper call for confirmation utterance (optimistic Play only)               |
| orchestrator | `orch.resolve`              | HTTP call to resolver `/play` or `/stop`                                   |
| orchestrator | `orch.tts.error`            | Piper call for error utterance (failure paths)                             |
| resolver     | `resolver.tier1`            | RSS attempt — `attrs.outcome ∈ {win, miss, skip}`                          |
| resolver     | `resolver.tier2`            | BBC API attempt — same `outcome`                                           |
| resolver     | `resolver.tier3`            | Playwright browser attempt — same `outcome`                                |
| resolver     | `resolver.mpv.first_playing`| mpv launch → state == `playing` (poll loop, currently 5s timeout)          |

The two derived headline numbers are computed by the collector from these spans:

- `wake → confirmation TTS audible` = `t_start(wake.capture)` → `t_start(orch.tts.confirm) + dur_ms(orch.tts.confirm)`
- `wake → first audio byte` = `t_start(wake.capture)` → `t_start(resolver.mpv.first_playing) + dur_ms(resolver.mpv.first_playing)`

### Decision 5: Collector is offline and dependency-light

`scripts/latency-waterfall.py` reads from one or more log sources (file paths, journalctl exports, `podman logs` dumps), parses JSON span lines, joins by `turn_id`, and prints:

- A waterfall view per turn (ASCII bar chart with stage names left-aligned, durations annotated).
- A summary table of recent turns: count, p50, p95 per stage; success rate per stage.

- **Chosen**: stdlib-only Python. No pandas, no rich, no ncurses. Reads stdin or file paths.
- **Alternative — Rust binary**: faster, distributable, but more friction for one-off filtering tweaks.
- **Alternative — duckdb on JSONL**: powerful but adds a dependency for what is fundamentally a join.

The collector exists in this repo at `scripts/latency-waterfall.py` and is *not* deployed anywhere; the developer runs it locally against pulled logs.

### Decision 6: Header tolerance, not enforcement

If `X-Radiobox-Turn` is missing on an inbound request, the receiving component generates its own UUID rather than rejecting the call. This means:

- Tier 1 can roll out one component at a time without breaking the pipeline.
- An external curl against `/listen` or `/play` still works.
- The collector can detect propagation failures by looking at `turn_id_origin: "self"` on stages that should never be the trace origin (e.g., `voice.intent` should always inherit from the satellite's `wake.capture`).

## Risks / Trade-offs

- **Cross-machine clock skew** → spans on satellite vs orchestrator vs VM may have `t_start_unix_ns` values that disagree by tens of ms. **Mitigation**: stage durations use monotonic clocks within a component; only inter-component gaps (e.g., satellite-to-orchestrator network time) are inferred from cross-machine timestamps and we accept ~10–50 ms noise. Acceptable for a system whose total latency is typically multiple seconds.
- **Log volume** → ~5–10 span lines per turn × 3 components, plus existing logs. **Mitigation**: negligible at single-user scale; revisit if Tier 2 introduces high-frequency synthetic traffic.
- **Orchestrator emits via `tracing` macros, but resolver via pino** → format consistency depends on each helper, not on a shared library. **Mitigation**: a single test per language asserts the exact JSON shape (round-trip parse + key check); collector's JSON parse is the ultimate cross-validator.
- **PII risk if `attrs` is misused** → utterance transcripts or audio could leak into `attrs`. **Mitigation**: helper signatures take typed scalars; reviewer rule documented in spec — `attrs` is bounded scalars, never free user text. Add a lint or schema check in a future iteration if violations occur.
- **Drop-on-error** → if a Rust `Span` guard panics inside a stage, we may not emit a closing line. **Mitigation**: helpers emit on `Drop` regardless of panic; explicit `end(ok=false)` is preferred but not required for correctness.
- **Resolver tier semantics** → `resolver.tier1`, `resolver.tier2`, `resolver.tier3` each emit a span even when skipped, which inflates noise. **Alternative considered**: emit only the winning tier. Rejected because we want to know how long the *failed* tiers took (a slow T1 dragging T2 is the kind of bug we're trying to find). `attrs.outcome` makes filtering trivial.
- **`orch.recv` envelopes the whole turn server-side** → it overlaps with every other orchestrator stage, making naive sums misleading. **Mitigation**: documented as the "outer" stage in the spec; collector renders it on a separate row above the inner stages in the waterfall.

## Migration Plan

1. Land `radiobox-common::span` plus a unit test. No behavioural change yet.
2. Land orchestrator instrumentation (`orch.recv`, `voice.intent`, `orch.resolve`, `orch.tts.confirm`, `orch.tts.error`). Tests assert spans appear in `tracing` output for both success and failure paths.
3. Land satellite instrumentation (`wake.capture`, `wake.dispatch`) + UUID generation + outbound header. Test asserts header is set and span emitted.
4. Land resolver helpers (`resolver.tier1`, `resolver.tier2`, `resolver.tier3`, `resolver.mpv.first_playing`) + inbound header parsing + outbound forwarding (resolver → mpv has no further hop, but the resolver also calls itself internally for some routes; check `playRoute.ts`). Tests assert per-tier spans.
5. Land `scripts/latency-waterfall.py` with a sample fixture log and a small self-test.
6. Document the workflow in a short README under `scripts/` covering: how to capture logs from each component, how to run the collector, how to read the output.

**Rollback**: revert in reverse order. Each step is independent; no schema migrations, no persisted state, no external services. The header is optional everywhere.

## Open Questions

- Should the satellite emit a span for the wake-word *model* itself (frames-since-detection latency)? Useful but requires changes inside the OpenWakeWord wrapper. **Default**: no for Tier 1; revisit if intent latency turns out to be dominated by capture-buffer flushing.
- Should resolver `tier3` (Playwright) emit sub-stages (`page.goto`, `aria.click`, `mpv.spawn`)? Almost certainly yes once we know T3 is the bottleneck — but defer to follow-up since T3 is currently the obvious slow path and any data here will reveal it.
- Where should logs be aggregated for the collector? **Default**: the developer runs `journalctl -u radiobox-* > /tmp/spans.jsonl` (or equivalent for podman) before running the script. A formal aggregator is Tier 2's problem.
