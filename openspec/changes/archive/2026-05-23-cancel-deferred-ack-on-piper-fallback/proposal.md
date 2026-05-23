## Why

The deferred speech ack from [`defer-speech-ack-with-tick`](../../changes/archive/) is anchored on the satellite's speech-end moment and cancelled by `/play-canned/<id>` arrivals. Piper-rendered prose answers do NOT touch the satellite — the orchestrator calls Piper directly via `tts_client.speak()` — so the cancel never fires, and the deferred ack collides on top of the Piper-spoken answer for every dynamic-prose fast skill (waste-collection, weather summaries, count-month, "what's playing", etc.). Surfaced during the `extend-waste-collection-mr-green` UTM rollout on 2026-05-23.

Phase 3 (Pi/UTM Quadlet) — touches satellite (Python) + orchestrator (Rust). No content tier or VPN impact.

## What Changes

- Add `POST /cancel-ack` to the satellite's loopback HTTP server. The endpoint wraps the existing `cancel_pending_ack("orchestrator_speech")` and returns 202. Idempotent: a call with no armed ack is a no-op success.
- Add `SatelliteClient::cancel_ack()` in the orchestrator. Tolerates transport errors silently (best-effort, same pattern as `play_canned` on the cancel side).
- Call `cancel_ack()` from `dispatch_confirmation` on the **Piper fallback path** — i.e. once `try_canned_short_circuit` has returned `None` and `speak_for_voice` is about to run. Fire-and-forget; do NOT block the Piper request on the cancel response.

Not in scope: changing the grace window, suppressing the ack for slow LLM-aggregator turns (Piper renders sub-300 ms so the cancel arrives well before the 1500 ms grace fires on any turn that reaches `speak_for_voice`), or refactoring the wake-loop dispatch paths.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `wake-word-loop`: the deferred-ack cancel list (currently `/play-canned/<id>` and the not-yet-wired `/say`) gains an explicit `POST /cancel-ack` arrival as a third cancel trigger, with its own scenario for the Piper-prose-answer collision case.
- `spoken-response`: the orchestrator's Piper-fallback path acquires a "cancel any pending satellite ack before speaking" step, recorded as a requirement so future TTS backends inherit it.

## Impact

- Satellite (Python): one new route in `satellite/src/wakeword.py`'s aiohttp app; reuses the existing `cancel_pending_ack` helper. No new threading or state.
- Orchestrator (Rust): one method on `SatelliteClient`; one call site in `crates/radiobox-orchestrator/src/confirmation.rs::dispatch_confirmation` (Piper fallback branch) and one call site in `speak_error` (errors are also Piper-rendered prose). New unit tests in both layers.
- No new env vars, no new dependencies, no breaking API changes.
- Deployment: requires bumped satellite image tag (per the pinned-image-tag convention in `group_vars/laptop_vms.yml` and `radiobox_pi.yml`).
