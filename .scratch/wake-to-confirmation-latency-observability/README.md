# Wake-to-confirmation latency observability per dispatch path

Status: unit 1 landed 2026-11-12 and deployed to the Studio 2026-11-14; remaining: unit 2 (Grafana rule, needs one real night, first one is the 06:30 run on 2026-11-14, + pi-wifi-dropoff-and-silence-alert) — ready-for-agent (refined 2026-11-11, Maz — **option A, rescoped to "derive and watch": path derived from existing spans (no `/listen` contract change, no activations schema change, no new span); per-path p50/p95 in the nightly turn-audit Loki metrics; one Grafana rule → ntfy**; see "## Refined 2026-11-11" — the sketch above is superseded) — was: ready-for-human (re-triaged 2026-07-21) — premise is stale: the 2026-06-18 wake-loop refactor collapsed the described 4 dispatch paths to 2, so the path taxonomy must be redesigned against current satellite/src/wakeword.py; also adds a dispatch_path field to POST /listen (cross-service contract change) + an activations-buffer spec delta. Note: unblocked on the span side by span-archive-missing-orchestrator-spans/01 (bare-JSON emitter decided 2026-07-21)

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

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz, option A)

- **Superseded:**
  - sketch A, the `dispatch_path` field on `/listen` and in the activations schema;
  - sketch B, a new `wake.turn` span.

  The path is **derived** from spans that already exist.
- Per-path wake → confirmation p50/p95 goes into the **nightly turn-audit metrics line** in
  Loki.
- **One Grafana alert** goes to ntfy: a path's daily p95 is more than **2×** its 14-day median,
  on a day with **at least 10 turns** on that path.
- Sketch C's CLI becomes "group the existing waterfall summary by path".

### Facts checked 2026-11-11

- Today's paths, distinguishable from emitted spans (`openspec/specs/latency-observability/spec.md`,
  "Satellite stages", "Orchestrator stages"):
  - **window 1**: the turn has `wake.capture`;
  - **after-boop second window**: the turn has `wake.capture_after_boop`;
  - **empty after strip**: the stripped-empty short-circuit `orch.recv` outcome. Confirm the
    exact outcome value in the orchestrator before keying on it;
  - leave anything else as `other`. Don't guess.
- `scripts/latency-waterfall.py` already derives `wake → confirmation TTS audible` and
  `wake → first audio byte` per turn. It's standard library only, which the spec requires.
- The nightly turn audit pushes one metrics JSON line per day through
  `tools/turn_audit/src/cli.py:233-237`, labels `{job: METRICS_JOB_LABEL, date}`, built by
  `tools/turn_audit/src/metrics.py:build_metrics`. The audit already joins spans by `turn_id`
  (`turns.py`, `span_parse.py`).
- Alert rules live in `deploy/nas/loki-grafana/grafana/provisioning/alerting/`. ntfy delivery is
  specified in `pi-wifi-dropoff-and-silence-alert` ("Refined 2026-11-11").

### Unit 1 — derive the path and add it to the metrics

- Write a pure function `dispatch_path(turn_spans) -> "window1" | "after_boop" | "empty_strip" | "other"`.
  Use it from both the turn audit and `latency-waterfall.py`. The waterfall must stay
  standard-library only, so either duplicate the ~10-line function with a shared test-vector
  file, or have the audit import from a standard-library-only module. Prefer the shared-vector
  test so the two can't drift.
- `latency-waterfall.py` gains a summary grouped by path: count, p50 and p95 of
  `wake → confirmation audible`. Keep the existing per-stage table.
- `build_metrics` adds, for each path:
  - `wake_to_confirm_ms: {path: {n, p50, p95}}`;
  - and the same for `wake_to_first_audio_ms`.

  Turns without the needed spans are counted under `missing`, not dropped silently.
- Tests:
  - path derivation on real span-shaped fixtures, one per path plus a mixed and an
    incomplete turn;
  - the metrics shape;
  - percentiles on small hand-computed sets.

### Unit 2 — Grafana rule (after unit 1 has pushed at least one real night; delivery needs `pi-wifi-dropoff-and-silence-alert`)

- `wake-confirm-latency-regression.yml`: for each path, fire when the day's p95 is more than 2×
  the median of the previous 14 daily p95s **and** the day's n is at least 10. Write it in LogQL
  over the metrics line (`| json`). If a 14-day baseline is awkward in Grafana's
  alert-query model, compute `baseline_p95_14d` in the audit and push it in the same line.
  The rule then compares two fields, which is simpler and testable in Python. Prefer that.
- It routes through the ntfy contact point. Extend that issue's YAML provisioning test to cover
  this rule.
- Tests: the baseline computation, including fewer than 14 days of history (no alert until 7
  days exist) and a low-n day (no alert).

### Acceptance

- One real night: the Loki metrics line carries `wake_to_confirm_ms` per path with plausible
  numbers. Window 1 should be roughly sub-second to a few seconds.
- `latency-waterfall.py` over a day of Pi spans prints the per-path table.
- Fire drill for the rule: push a synthetic metrics line, or force the rule. An ntfy push
  arrives.

## Comments

- 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic): unit 1 landed. `dispatch_path` exists in both `scripts/latency-waterfall.py` and `tools/turn_audit/src/metrics.py`, both tested against the shared `scripts/fixtures/dispatch_path_vectors.json`. The waterfall prints a per-path summary; `build_metrics` adds per-path `wake_to_confirm_ms` and `wake_to_first_audio_ms` blocks with a `missing` count. OpenSpec delta in `openspec/changes/wake-confirm-latency-by-path/`; `deploy/test-all.sh` now runs the waterfall tests.
  - Critic finding fixed (not rebutted): `turn_records` is now a required keyword argument of `build_metrics` (no default), so dropping the cli.py wiring raises TypeError instead of silently pushing `{n:0}` paths. Existing test calls pass `turn_records=[]`; new `test_build_metrics_requires_turn_records` mutation-checked (restoring a default turns it red).
  - Gate: turn_audit 208 passed, waterfall 15 OK, `make test-local` exit 0.
  - Deferred: unit 2 (Grafana rule) and the real-night acceptance check.
- 2026-11-14 (Claude, deploy approved by Maz): `make deploy-macstudio` run on the Studio from the clean tree at `15a67b43`, 00:04 CET, exit 0. It installed the unit 1 turn-audit source (installed tree identical to `tools/turn_audit`) and a new ASR binary (the installed one dated from 2026-11-01), and reloaded both LaunchDaemons.
  - ASR after the restart: `eval-asr --manifest sounds/manifest.toml` against `192.168.1.117:8645` answered 91/91, p50 280 ms, p95 336 ms, gate PASS; `make verify-pi-asr` exit 0.
  - Turn audit: the installed CLI run for 2026-11-12 into a scratch report root with `--no-push-nas --no-push-metrics` exited 0. `build_metrics` returned `wake_to_confirm_ms` window1 n=7, p50 1925, p95 26060, missing 7; `wake_to_first_audio_ms` window1 n=2, p50 7349, p95 8109, missing 12; the other three paths n=0. Nothing was pushed to Loki or the NAS by this check.
  - The first real night with the per-path blocks in Loki is the 06:30 run on 2026-11-14 (auditing 2026-11-13). Unit 2's "one real night" starts there.
  - Not looked into: the 26 s window1 p95 on 2026-11-12 (one slow turn out of seven).
