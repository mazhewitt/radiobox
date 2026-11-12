## Why

Wake → confirmation latency differs sharply between the first capture window and the after-boop second window, but nothing reports it per path, so a regression on one path hides in the blended numbers (.scratch/wake-to-confirmation-latency-observability, unit 1, option A "derive and watch").

## What Changes

- A pure `dispatch_path(turn_spans)` classifies each turn as `window1`, `after_boop`, `empty_strip` or `other` from spans that already exist (`wake.capture`, `wake.capture_after_boop`, `orch.recv.attrs.stripped_empty`). No new span, no span-schema change, no `/listen` or activations change.
- `scripts/latency-waterfall.py` prints a per-path wake → confirm table and anchors the headline numbers on either live-capture span.
- The nightly turn-audit metrics line gains `wake_to_confirm_ms` and `wake_to_first_audio_ms`, each `{path: {n, p50, p95}, missing}`.
- Both copies of `dispatch_path` are pinned by `scripts/fixtures/dispatch_path_vectors.json`.

## Impact

- `scripts/latency-waterfall.py`, `tools/turn_audit/src/metrics.py`, `tools/turn_audit/src/cli.py`; waterfall tests now run in the `make test-local` gate.
- Unit 2 (Grafana alert) is out of scope.
