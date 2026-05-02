## Why

"Hey Jarvis stop" can fail on the UTM VM while playback is active even though wake-word playback commands such as "Hey Jarvis play Desert Island Discs" work. The current fixture E2E covers wake-word-to-playback startup, but it does not isolate the stop path across speech understanding, orchestrator playback control, resolver/mpv state, UTM audio conditions, and live wake-word capture.

## What Changes

- Add an end-to-end diagnostic ladder for playback-control stop commands while content is already playing.
- Add a Lima fixture test that proves `sounds/play-desert-island-discs.wav` can start playback and `sounds/stop.wav` can stop it through orchestrator `/listen` and resolver `/stop` without live audio hardware.
- Add a wake-word fixture test that starts playback, feeds a wake-word stop fixture through `radiobox-wakeword.service`, and verifies playback stops.
- Reuse the same fixture tests against UTM before manual live mic validation.
- Add a manual UTM wake-word checklist that identifies whether failure is in wake detection, `/listen` dispatch, speech intent, resolver stop, or mpv/audio state.
- Preserve Lima as the null-audio deterministic gate and UTM as the audio-device validation target for Phase 2 satellite work.

## Capabilities

### New Capabilities

### Modified Capabilities

- `wake-word-loop`: require fixture coverage for wake-word stop commands while playback is already active, plus manual live UTM diagnostics.
- `speech-understanding`: require audio and wake-word captured stop utterances to resolve to `playback_control` action `stop` with source-independent behavior.
- `playback`: require E2E verification that a stop command delivered through the voice pipeline reaches resolver-owned playback and leaves the VM playback state stopped/idle.

## Impact

- Adds or extends deploy-side E2E scripts under `deploy/satellite/tests/`.
- Uses existing corpus files under `sounds/`, plus a wake-word stop fixture such as `wake-stop.wav` if not already present.
- Exercises deployed Lima and UTM satellite targets through existing `VM_PROVIDER`, `VM_HOST`, `VM_USER`, and `VM_INSTANCE_NAME` targeting.
- Reads diagnostics from `radiobox-wakeword.service`, `radiobox-orchestrator.service`, `radiobox-resolver.service`, resolver `/state`, and the resolver container's mpv process state.
- No API shape changes are intended; failures should produce better test output and operator diagnostics, not new runtime behavior.
