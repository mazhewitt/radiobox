## Context

The satellite arms a deferred speech ack at `T_end + RADIOBOX_ACK_GRACE_MS` (default 1500 ms) and cancels it when a result-bearing arrival lands. Today the only wired-up cancel is `POST /play-canned/<id>` (see `satellite/src/wakeword.py:1715`). The wake-word-loop spec also lists `/say` as a cancel trigger, but that endpoint was never added — the orchestrator's TTS client (`crates/radiobox-orchestrator/src/tts.rs`) hits the Piper service directly on the VM, bypassing the satellite entirely.

This was tolerable while every fast skill produced a canned WAV. With the growing set of fast skills whose answer is **dynamic prose** (waste-collection, weather summaries, count-month, "what's playing", etc.), the orchestrator falls through `try_canned_short_circuit` → `speak_for_voice` → Piper, and the deferred ack collides on top of the prose at roughly the 1.5 s mark.

The bug was reported in `.scratch/deferred-ack-collides-with-piper-tts/README.md` after the `extend-waste-collection-mr-green` rollout on 2026-05-23.

## Goals / Non-Goals

**Goals:**

- Make the deferred ack cancel reliably whenever the response is going to be Piper-rendered prose, not just when it's a canned WAV.
- Keep the canned-ack short-circuit path unchanged.
- Keep Piper layered as a generic TTS service — no satellite knowledge inside Piper.
- Keep the cancel best-effort: a flaky satellite must not block or delay the Piper request.

**Non-Goals:**

- Tuning `RADIOBOX_ACK_GRACE_MS`. The cue itself is fine; the collision is the bug.
- Suppressing the ack for slow LLM-aggregator turns. Piper renders sub-300 ms, so a cancel issued at the Piper-fallback decision lands well inside the 1500 ms grace on every turn that reaches `speak_for_voice`. If we later observe the ack firing before the cancel hits, we add a "fast-skill flag" gate — defer until the data says so.
- Refactoring the wake-loop dispatch paths (tracked separately in [`wake-loop-four-dispatch-paths-refactor`](../wake-loop-four-dispatch-paths-refactor/)).
- Adding the previously-spec'd `/say` endpoint. We don't need an orchestrator-driven WAV-on-the-satellite path; we just need to silence the pending ack.

## Decisions

### Decision 1: Cancel from the orchestrator, not from Piper

The cancel call lives in the orchestrator's `dispatch_confirmation` (and `speak_error`), not in the Piper service.

**Why:** Piper is a generic TTS backend shared with potential future synthesisers (Coqui, etc.). Teaching it about the satellite would be a layering violation — it would need a satellite URL, a retry policy, and knowledge of the wake-loop's ack state. The orchestrator already owns the satellite client and already makes the "canned vs Piper" decision; this is the natural seam.

**Alternative considered:** Have Piper notify the satellite on `/speak` start. Rejected: layering violation, and would couple the TTS-backend lifecycle to the satellite's availability.

**Alternative considered:** Drop the deferred ack entirely and rely on the speech-end tick alone. Rejected: the ack carries useful "I'm working on it" semantics for slow turns; we only need to suppress it on fast-Piper turns where the answer beats the grace.

### Decision 2: Fire-and-forget cancel; do not block Piper on it

`dispatch_confirmation` spawns the cancel and immediately proceeds to `speak_for_voice`. A failed or slow cancel must not delay or fail the Piper response — at worst we get one collision on the next turn after a satellite hiccup.

**Why:** The cancel is a hint to suppress a cosmetic cue. Treating it as load-bearing would invert the priority — Piper is the actual answer the user is waiting for.

**Implementation note:** `SatelliteClient::cancel_ack()` returns `Result<(), SatelliteError>` for testability and for symmetric error logging at WARN. The call site uses `tokio::spawn` (or an awaited call inside `tokio::time::timeout` with a tight budget like 100 ms) and logs at WARN on failure — it does NOT propagate the error. We'll pick the spawn approach unless test coverage forces otherwise; it's simpler and avoids a synchronous dependency.

### Decision 3: Idempotent endpoint, no turn-id correlation

`POST /cancel-ack` takes no body. It calls `cancel_pending_ack("orchestrator_speech")` and returns 202 unconditionally (no armed ack → no-op).

**Why:** The satellite already tracks "the currently-armed ack" as a single piece of state — there can only be one at a time per the existing design. Correlating by turn-id would add complexity for a case that can't happen (the orchestrator is single-threaded per turn from the dispatch-decision standpoint). Idempotency means spurious calls — including from `speak_error` on a turn that never armed an ack — are safe.

**Alternative considered:** Require a `turn_id` body and reject mismatches. Rejected as premature; we can add it if cross-turn races appear in practice.

### Decision 4: Call from `speak_error` too

Both `dispatch_confirmation` (Piper fallback branch) and `speak_error` route through `speak_for_voice` → Piper. Error prose has the same collision risk on a fast-error turn (e.g., "I didn't catch that"), so both call sites cancel.

**Why:** Errors are Piper-only by current design (`speak_error` has no canned short-circuit), so the collision risk is universal there.

## Risks / Trade-offs

- **Risk:** Satellite endpoint goes down → ack still fires on top of prose. **Mitigation:** This is the current behaviour, so we're not regressing. Log at WARN on cancel failure so the diagnostic is visible.
- **Risk:** Cancel arrives after the ack timer already fired but before the ack starts playing. **Mitigation:** The existing `cancel_pending_ack` semantics handle this — once `ack_in_progress` is set, the cancel is a no-op and the ack plays to completion (acceptable, same as the existing `/play-canned` race).
- **Risk:** Slow LLM-aggregator turn that reaches `speak_for_voice` after the grace fires. **Mitigation:** The cancel is called at the *Piper-fallback decision point*, not when Piper finishes rendering. The decision point is reached the instant `try_canned_short_circuit` returns `None`, well before the LLM aggregator runs in the upstream path. Per the spec, `/play-canned` and `/cancel-ack` are equivalent cancel triggers — the slow-turn case continues to be served by the existing "fire the ack, then play the result" behaviour. We do NOT speculatively cancel before the orchestrator knows the response shape.
- **Trade-off:** We accept the layering bias toward "orchestrator orchestrates, satellite executes." Adding a cancel endpoint keeps that bias clean; pushing the logic into Piper would muddy it.

## Migration Plan

1. Ship the satellite endpoint first (backward compatible — older orchestrators just never call it).
2. Ship the orchestrator call after, behind no flag. Pin the satellite image tag bump in `group_vars/laptop_vms.yml` and `radiobox_pi.yml` so the deployed satellite has the endpoint.
3. UTM smoke per the test plan; then promote to Pi.

No rollback gymnastics: reverting either side leaves the system in a known-working (pre-fix) state because the call is best-effort.
