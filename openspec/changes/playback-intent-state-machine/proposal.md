## Why

The orchestrator's pause/unpause logic does not track *why* playback is currently paused, so it can't tell "ducked for the listen window" apart from "user explicitly stopped". Three user-visible bugs fall out of this gap:

1. **False wake leaves radio paused.** `/listening/start` ducks; satellite bails on no-speech without calling `/listen`; orchestrator's pause is orphaned forever (radio stays dead until manual re-play).
2. **Skill auto-resume after user stop.** After "Jarvis, stop", a follow-up turn that lands on any skill with `should_unpause_after: true` (weather, now_playing, BBC, …) unpauses Spotify or the resolver — resurrecting audio the user just turned off.
3. **Error path auto-resume.** `finalize_listen_error` calls `attempt_implicit_unpause` unconditionally, so a misroute or transient failure after a user stop also resurrects audio.

All three are symptoms of the same root cause: per-skill `should_unpause_after` booleans encode "what kind of skill is this" instead of "what state was playback in before the listen window?".

This change is Phase 3 (on-VM containers) hardening. It improves the perceived reliability of the kitchen Pi and is a prerequisite to the [D] live-radio playback robustness cluster, which assumes the orchestrator side correctly tracks playback intent.

## What Changes

- **NEW: orchestrator-side `PlaybackIntent` state machine** with states `IDLE`, `PLAYING`, `LISTEN_DUCKED`, `USER_STOPPED`. State transitions are driven by play/stop/pause skill dispatches and `/listening/start` / listen-end events.
- **CHANGE: `attempt_implicit_unpause` becomes state-aware** — it resumes only when the state was `LISTEN_DUCKED`, never from `USER_STOPPED` or `IDLE`. Per-skill `should_unpause_after` flags are removed.
- **NEW: satellite POSTs `/listening/cancel`** to the orchestrator on the VAD no-speech bail path and the after-boop no-speech path. The orchestrator ends the listen state on receipt (resuming if `LISTEN_DUCKED`, no-op otherwise). This closes the false-wake-paused bug at its source.
- **NEW: `/listening/start` watchdog backstop.** A timer arms when the orchestrator handles `/listening/start` and is cancelled by either a matching `/listen` or `/listening/cancel`. If neither arrives within ~20 s, the orchestrator treats the listen window as abandoned and ends the state. Catches catastrophic satellite failure between start and cancel.
- **CHANGE: `finalize_listen_error`** invokes the new state-aware end-of-listen path instead of always unpausing.
- **OUT OF SCOPE (deferred):** Spotify "stop = pause" semantics. Spotify `Stop` continues to map to `spotify_client.pause()`; this change makes that safe at the orchestrator level. A future change can revisit whether `Stop` should disconnect the Connect session.
- **OUT OF SCOPE (separate change):** the live-radio + playback robustness cluster (`live-restart-mpv-buffer-shallow`, `playback-watchdog-respawn-outside-queue`, `utm-tts-aplay-device-busy-during-mpv-play`).

## Capabilities

### New Capabilities

_(none — this is a refinement of existing audio-duck / wake-word capabilities)_

### Modified Capabilities

- `audio-duck-on-wake`: the "Audio automatically unpauses after voice pipeline completes" requirement is restructured around an explicit `PlaybackIntent` state machine. The "no-unpause guard set" (today: a per-skill flag) becomes "resume only when state was `LISTEN_DUCKED`". A new requirement covers `/listening/cancel` and the watchdog backstop.
- `wake-word-loop`: the no-speech bail and after-boop bail requirements gain a "POST `/listening/cancel`" obligation so the orchestrator can release the listen state when the satellite gives up without dispatching `/listen`.

## Impact

**Affected code (Rust orchestrator):**
- `crates/radiobox-orchestrator/src/server.rs` — `ServerState` gains a `playback_intent` field (replacing or accompanying `current_provider`).
- `crates/radiobox-orchestrator/src/http.rs` — `attempt_implicit_unpause` becomes state-aware; `listening_start_handler` arms the watchdog and records the pre-duck state; new `listening_cancel_handler`; `finalize_listen_error` uses the state-aware end path; the success path stops calling `attempt_implicit_unpause` based on `should_unpause_after`.
- `crates/radiobox-orchestrator/src/skills/*.rs` — `should_unpause_after` field removed from `SkillOutcome`; call sites updated. Skills no longer carry resume policy.
- New module `crates/radiobox-orchestrator/src/playback_intent.rs` (or similar) for the state struct and transitions.

**Affected code (Python satellite):**
- `satellite/src/wakeword.py` — POST `/listening/cancel` on the `wake.no_speech` (first window) and `wake.no_speech_after_boop` (after-boop) paths. Fire-and-forget with short timeout; failures logged at WARN only.

**Tests:**
- New orchestrator unit tests for state transitions (`IDLE`→`LISTEN_DUCKED`→`PLAYING`, `PLAYING`→`USER_STOPPED`→`LISTEN_DUCKED`→`USER_STOPPED`, watchdog fires, cancel arrives before listen, etc.).
- Updated existing /listen and /listening/start integration tests to assert resume-or-not based on prior state rather than skill flag.
- New regression tests covering each of the three bugs by name (false-wake-paused, stop-then-weather, stop-then-error).

**Specs touched:**
- `openspec/specs/audio-duck-on-wake/spec.md` (delta with rewritten unpause-after requirement + new state-machine/cancel requirement).
- `openspec/specs/wake-word-loop/spec.md` (delta extending the no-speech bail and after-boop bail requirements to POST `/listening/cancel`).

**Deployment:** ship satellite + orchestrator together. The orchestrator-only watchdog backstop tolerates an older satellite (no cancel POSTs), so a brief skew during rollout degrades to today's behavior on the false-wake path only.

**No data migration.** All state is in-memory; on orchestrator restart, `PlaybackIntent` starts at `IDLE` regardless of what the resolver thinks (same as `current_provider` today).
