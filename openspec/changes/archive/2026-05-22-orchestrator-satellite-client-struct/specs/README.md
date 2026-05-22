# Spec deltas: none

This change is a pure orchestrator-side refactor of how Rust code talks to the satellite's HTTP API. No user-facing capability changes shape, semantics, or contract.

## Capabilities checked and left untouched

The following specs reference the satellite's HTTP surface and/or chime/duck/canned behaviour. Each was inspected; none requires a delta for this change:

- `voice-timers` — timer-fire chime flow uses `/chime/start` and `/chime/stop`. Sequencing, timeouts, and observable behaviour are preserved.
- `audio-duck-on-wake` — wake-time duck/restore uses `/chime/duck` and `/chime/restore`. Semantics preserved.
- `spoken-response` — canned-confirm short-circuit uses `/play-canned/<id>` with Piper fallback on 404. The orchestrator still falls back to Piper on `NotFound` (now expressed as `Err(SatelliteError::NotFound { … })` instead of `Ok(PlayCannedOutcome::NotAvailable { reason: "unknown_canned_id" })` — internal representation only).
- `wake-word-loop`, `device-health`, `latency-observability`, `orchestrator-packaging` — incidental references to the satellite; no behaviour change.

If verification later finds an observable behavioural change anywhere, treat it as a bug in the refactor (see tasks.md task 7 — verification & regression checks), not a missing spec delta.
