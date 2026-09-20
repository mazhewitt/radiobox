# Wake-to-confirmation latency observability per dispatch path

Status: ready-for-human (re-triaged 2026-07-21) — premise is stale: the 2026-06-18 wake-loop refactor collapsed the described 4 dispatch paths to 2, so the path taxonomy must be redesigned against current satellite/src/wakeword.py; also adds a dispatch_path field to POST /listen (cross-service contract change) + an activations-buffer spec delta. Note: unblocked on the span side by span-archive-missing-orchestrator-spans/01 (bare-JSON emitter decided 2026-07-21)

## What

We have per-stage spans (`voice.asr`, `voice.intent`, `orch.resolve`,
`orch.tts.confirm`) but no aggregate "wake → user-audible
confirmation" view per dispatch path. Unified-barge-in shipped 4
dispatch paths with different latency profiles; without per-path
aggregation we won't notice when one degrades.

## Why this matters

The four dispatch paths are:

| Path | Trigger | Expected wall-clock |
|---|---|---|
| 1. Live-VAD speech-seen | "hey jarvis play radio 4" one-shot | 600-1200 ms (regex) / 7-10 s (LLM) |
| 2. Preroll-rescue | "hey jarvis stop" short one-shot | 400-800 ms (regex) / 5-8 s (LLM) |
| 3. Boop-then-listen second window | "hey jarvis ... stop" | 1500-3500 ms total (includes user pause + boop + capture) |
| 4. Empty-after-strip short-circuit | "hey jarvis" alone | 100-300 ms (no LLM, no resolver) |

If path 1 latency creeps from 600 ms to 1500 ms because gemma is
cold, or path 4 starts taking 800 ms because the satellite's
/play-canned/boop is slow on a particular host, we should see it
without manually grepping logs.

## Implementation sketch

### A. Extend activations records with path classifier

Add a `dispatch_path` field to `ActivationEvent` (and the on-disk JSON
schema):

```json
{
  "schema": "radiobox.activation/v1",
  "turn_id": "...",
  "dispatch_path": "live_speech | preroll_rescue | boop_then_listen | empty_short_circuit",
  ...
}
```

The satellite knows which path it took. It already POSTs `/listen`
with a `source` field — we'd extend to include `dispatch_path` as a
multipart field, and the orchestrator passes it through into the
activations record.

For path 4 (empty-after-strip) the path is determined ON the
orchestrator — that's fine, just set the field when the
stripped-empty short-circuit fires.

### B. Add a wake-to-confirm span at the satellite

The satellite already emits `wake.capture` and `wake.dispatch` spans.
Add an enclosing `wake.turn` span that:
- Starts at wake-detect time T
- Ends when the satellite either dispatches successfully OR returns
  to listening (boop + no follow-up)
- Records `dispatch_path` as a span attr

Total span duration = "wake-to-orchestrator-200" timing. Combined
with the orchestrator's `orch.recv` span we get the full picture.

### C. Local CLI for path mix

A tiny `scripts/activation-latency.py` (or `make activation-stats`)
that reads the activations volume on a host and prints:

```
Last 100 turns:
  live_speech       42  median=1234ms p95=3210ms
  preroll_rescue    11  median=752ms  p95=1880ms
  boop_then_listen  18  median=2850ms p95=4100ms
  empty_short_circuit 9 median=210ms  p95=380ms
  error             20  median=8500ms p95=12000ms
```

That's enough to spot regressions without standing up Grafana.

### D. (Stretch) Prometheus exporter

For longer-term observability, the orchestrator could expose a
`/metrics` endpoint with per-path histogram. Out of scope for the
initial cut; the CLI above gives 80% of the value.

## Effort estimate

- A. Path classifier on activations records: ~40 LOC, 1 small spec
  delta to `activations-buffer/spec.md` (extend the schema).
- B. Wake-turn span: ~30 LOC on satellite, no spec change.
- C. CLI script: ~80 LOC standalone Python; reads the JSON files,
  prints summary.

## Related

- `crates/radiobox-orchestrator/src/activations.rs` — the on-disk
  schema this extends
- `openspec/specs/activations-buffer/` — the spec that anchors the
  schema (would need a small ADDED block for `dispatch_path`)
- `.scratch/archive/openwakeword-late-fire-tuning/` — needs the
  `wake_to_command_gap_ms` attr; same observability work
- wake-loop dispatch-path refactor — SHIPPED 2026-06-18 (collapsed the
  4 paths described above to 2). This issue should be re-triaged against
  the current 2-path loop before any implementation.
