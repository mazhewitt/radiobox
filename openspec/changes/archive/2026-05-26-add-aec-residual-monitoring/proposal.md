## Why

At high playback volume the kitchen Pi's wake word stops firing reliably — the XVF3800's on-chip AEC isn't cancelling enough of the speaker signal and the residual masks the user's voice. Before tuning any AEC parameter we need continuous visibility into how much energy the AEC is leaving in the signal. The XVF3800 already exposes AEC residuals on the R channel of its production mux; today the wake loop opens mono and ALSA's plug layer silently discards R. Phase 0 of `.scratch/wakeword-high-volume-aec/` calls for surfacing that channel as a structured log metric so volume-dependent AEC behaviour becomes observable in journald with zero manual measurement sessions — just play music and read the log.

## What Changes

- Wake word loop opens the ALSA capture device with `channels=2` when `RADIOBOX_WAKE_HARDWARE_AEC=true`; non-AEC hosts (UTM, fixture mode) keep mono capture unchanged.
- L channel is fed to OpenWakeWord exactly as today — iterator API still yields mono frames; the frame consumer is unchanged.
- R channel is reduced to a rolling RMS and emitted as `aec.residual rms_db=<value>` to journald on a fixed cadence (~10 s).
- Existing test mocks for `alsa_frames` updated to accept the new keyword argument; behavioural tests for the mono path are not changed.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `wake-word-loop`: capture path gains an optional stereo mode on hardware-AEC hosts and surfaces AEC residual energy as a structured log metric. Detection behaviour and dispatch contract are unchanged.

## Impact

- Code: `satellite/src/wakeword.py` (`alsa_frames`, `run_loop`); satellite unit tests that stub `alsa_frames`.
- Config: optional reuse of the existing `RADIOBOX_WAKE_HARDWARE_AEC` flag — no new env var; no Quadlet or Ansible change required.
- Deployment: Pi only (kitchen, XVF3800). UTM and Lima paths unaffected because `RADIOBOX_WAKE_HARDWARE_AEC` is false there.
- Phase: Phase 3 — diagnostic prerequisite for AEC tuning work tracked in `.scratch/wakeword-high-volume-aec/`.
- No new dependencies, no schema change, no breaking API.
