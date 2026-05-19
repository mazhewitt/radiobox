# False wake leaves radio paused — no resume on satellite no-speech bailout

Status: done — fixed in `openspec/changes/archive/2026-05-19-playback-intent-state-machine/` (commit 72acd5d). Both suggested fixes shipped: satellite `post_listening_cancel` on both no-speech bailout sites (`satellite/src/wakeword.py:1247`, `:1332`) AND orchestrator listen watchdog backstop (`RADIOBOX_LISTEN_WATCHDOG_MS`, default 20 s). E2E regression `deploy/satellite/tests/wake-false-wake-resume-e2e.sh`. Verified live on UTM and Pi.
Priority: high
Reported: 2026-05-18
Reporter: mazda (heard a boop while listening to the radio; playback stopped and never resumed)

## Symptom

Radio was playing on the kitchen Pi. User heard the wake-ack boop, then the radio stopped. It never came back on its own — required a manual `play radio 4` to resume.

## Reproduction from the journal (2026-05-18 18:56:15)

```
18:56:15  wakeword   wake detected model=hey_jarvis confidence=0.612 capturing 4000 ms
18:56:15  resolver   POST /pause  → 200          ← orchestrator ducks radio via /listening/start
18:56:15  wakeword   wake.capture_open t_since_detect_ms=217 preroll_bytes=20480
18:56:16  wakeword   wake.capture            vad_speech_ms=0, vad_no_speech_bailed=true
18:56:16  wakeword   wake.no_speech          no_speech_ms=500
18:56:19  wakeword   wake.capture_after_boop vad_speech_ms=0, vad_no_speech_bailed=true
18:56:19  wakeword   wake.no_speech_after_boop model=hey_jarvis — returning to listening
```

After 18:56:19 the resolver logs are silent. No `/play`, no `/unpause`, no `/listen`. The radio stays paused.

## Root cause

There is no signal from satellite → orchestrator on the no-speech bailout path.

- `satellite/src/wakeword.py:1080` POSTs `/listening/start` on wake — orchestrator [pauses the radio in `http.rs:1154`](../../crates/radiobox-orchestrator/src/http.rs#L1154).
- `satellite/src/wakeword.py:1257` logs `wake.no_speech_after_boop` and `continue`s the loop — **no follow-up HTTP call to the orchestrator.**
- The orchestrator only ever calls `attempt_implicit_unpause` from the `/listen` success and error paths ([`http.rs:1168`, `http.rs:1221`](../../crates/radiobox-orchestrator/src/http.rs#L1168)). If `/listen` is never called, nothing unpauses.
- The pre-boop no-speech path (the first `vad_no_speech_bailed=true` at 18:56:16) has the same gap.

So: false wake → boop → no speech → satellite gives up locally → orchestrator's pause is orphaned forever.

The 0.612 confidence is on the low end of the threshold but inside it — false wakes at this level are an expected ongoing reality, not a bug to chase upstream. The right fix is to make the pause survive a false wake gracefully.

## Suggested fix shapes

Two reasonable directions; pick one, not both.

**A. Satellite tells orchestrator the turn ended (preferred).** Add `POST /listening/cancel` (or extend `/listening/start` with a follow-up) called from both no-speech bailout sites in `wakeword.py`. Orchestrator handler calls `attempt_implicit_unpause(state)` and `state.chime.restore_after_listen()` — the same two lines `finalize_listen_error` already runs. This makes the satellite explicit about turn lifecycle; matches the existing chime/restore pattern.

**B. Orchestrator watchdog on `/listening/start`.** Spawn a timer (e.g. 6–8 s) that runs the same implicit-unpause + chime-restore if no `/listen` arrives in time. Cancelled when `/listen` lands. Tolerates buggy/crashed satellites; downside is a delay before the radio comes back (user already noticed silence today within ~4 s).

A is tighter and matches the rest of the satellite-orchestrator turn protocol; B is a useful belt-and-braces backstop. Either alone resolves the symptom.

## Why high

- Direct user-visible regression: radio dies and stays dead on a single false wake.
- False wakes at the current 0.5–0.6 confidence band are not rare — this will fire repeatedly.
- The fix surface is small (one new endpoint or one timer; same restore primitives already exist).

## Adjacent issues

- [[wake-fixture-vad-bails-after-detect]] — same `vad_no_speech_bailed=true` shape, but that one was about a fixture-vs-VAD mismatch in test mode. This one is about the *live consequence* of the same bailout — the orchestrator side has no cleanup, which the fixture context didn't expose because there was no radio playing to leave paused.
- [[wake-late-fire-instrument-gap]] — wake detection timing.
- [[canned-ack-overlaps-confirmation]] — different timing issue on the same path.

## Acceptance

A false wake during playback must leave the radio playing within ≲1 s of the no-speech bailout (or ≲ watchdog interval, depending on fix). Reproduce by running playback + intentionally near-threshold wake (no speech after) — the journal should show a resume / unpause after the no-speech bailout, and the resolver should observe `/play` or `/unpause`.
