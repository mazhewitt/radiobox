## Context

Radiobox currently has separate confidence points for voice intent, resolver-owned playback, and wake-word capture. The existing deploy-side wakeword fixture E2E proves that a wake-word fixture can reach `/listen` and start playback, but it does not cover the second-command case where playback is already active and the user says "Hey Jarvis stop".

The target failure is observed on the UTM VM, which is the Phase 2 live audio validation environment. Lima remains useful as a deterministic null-audio gate because it can run the deployed services and fixture tests without `/dev/snd`. The affected code paths are:

- `deploy/satellite/tests/` for deploy-side E2E scripts.
- `sounds/` for command and wake-word fixtures.
- `satellite/src/wakeword.py` for fixture/live wake-word dispatch behavior.
- `crates/radiobox-orchestrator/src/http.rs` for `/listen`, voice execution, and playback-control forwarding.
- `resolver/src/playRoute.ts` and `resolver/src/playback.ts` for `/stop`, `/state`, and mpv process state.

No new dependencies are needed.

## Goals / Non-Goals

**Goals:**

- Add a deterministic Lima E2E that starts playback from an audio command and then stops it from an audio command.
- Add a wakeword fixture E2E that validates stop dispatch through `radiobox-wakeword.service` while playback is active.
- Reuse the same tests against UTM so fixture failures are separated from live mic/audio-duplex failures.
- Provide diagnostics that identify the failing boundary: wake detection, dispatch, speech intent, orchestrator playback control, resolver stop, or mpv state.
- Preserve the existing `sounds/manifest.toml` expectations for `play-desert-island-discs.wav` and `stop.wav`.

**Non-Goals:**

- Do not change the `/listen`, `/say`, resolver `/play`, resolver `/stop`, or resolver `/state` API shapes.
- Do not introduce a new playback-control mechanism outside resolver-owned playback.
- Do not require Lima to expose live audio hardware.
- Do not make live manual wakeword testing the first automated gate; it remains the final validation step after fixtures pass.

## Decisions

1. Use a ladder of increasingly realistic tests.

   The first gate posts `sounds/play-desert-island-discs.wav` and `sounds/stop.wav` directly to orchestrator `/listen`. This isolates speech intent and playback control without involving wake detection. The next gate drives `radiobox-wakeword.service` in fixture mode with a wake-word stop fixture. The final gate uses UTM live ALSA input manually.

   Alternative considered: start with live UTM mic testing. Rejected because it conflates wake detection, mic routing, active playback noise, model intent, and resolver stop behavior.

2. Keep Lima as the deterministic deploy target.

   Lima with null audio can still prove resolver state transitions and mpv-null playback behavior. That gives a stable baseline before UTM-specific audio passthrough is involved.

   Alternative considered: only test UTM because the bug is seen there. Rejected because a Lima pass/UTM fail is valuable signal, and Lima is cheaper to run in repeated development loops.

3. Validate both response envelopes and runtime state.

   The scripts should assert the `/listen` envelope reports `tool=play_podcast` for play and `tool=playback_control` with `action=stop` for stop. They should also poll resolver `/state` and verify the resolver container no longer has an active mpv process after stop.

   Alternative considered: rely only on HTTP responses. Rejected because a successful orchestrator response can still mask a resolver/mpv state problem.

4. Add a real wake-word stop fixture.

   `sounds/stop.wav` is a command utterance, not necessarily a wake-word utterance. Wakeword fixture mode must receive audio containing the wake phrase and the stop command, e.g. `wake-stop.wav`, so OpenWakeWord is exercised before `/listen` dispatch.

   Alternative considered: reuse `sounds/stop.wav` in wakeword fixture mode. Rejected because it would not prove wake detection unless the file already contains "Hey Jarvis".

5. Make diagnostics first-class output.

   On failure, scripts should print the recent wakeword, orchestrator, resolver, and mpv/container diagnostics needed to classify the fault. This is more useful than a bare assertion failure for VM audio issues.

## Risks / Trade-offs

- Wake-word stop fixture may not exist yet -> Add it explicitly or skip the wakeword fixture test with a clear message until the fixture is installed on the guest.
- BBC podcast playback can be network-dependent -> The test should report resolver tier and source; failures before stop should be classified as setup/playback-start failures, not stop failures.
- Stop may return `idle` in resolver state rather than `stopped` -> Accept either terminal non-playing state when validating the resolver-owned mpv path.
- UTM live mic behavior can differ while speakers are playing -> Fixture tests must pass first, then manual testing should inspect live capture and wake confidence logs under active playback conditions.
- OpenSpec CLI emits telemetry network errors in the sandbox -> Treat those as non-blocking as long as local artifact/status operations complete.
