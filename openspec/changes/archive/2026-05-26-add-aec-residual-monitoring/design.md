## Context

The XVF3800's production capture mux exposes two channels: L = AEC'd beamform (what OpenWakeWord consumes today), R = AEC residuals (what the AEC could not cancel). The wake loop in `satellite/src/wakeword.py` currently opens the ALSA device at `channels=1`, so the kernel's ALSA plug layer downmixes 2→1 and the R channel is silently lost. Without R-channel visibility we have no way to observe AEC behaviour across playback volumes, which is the blocker for the wider AEC tuning work in `.scratch/wakeword-high-volume-aec/`.

The Pi already exports a `RADIOBOX_WAKE_HARDWARE_AEC` boolean (currently used to gate the preroll-rescue path). The non-AEC deployments (UTM, Lima, fixture-mode tests) leave it false and must continue to receive mono frames through the same code path.

## Goals / Non-Goals

**Goals:**

- Make AEC residual energy continuously observable in journald on the Pi.
- Zero impact on detection accuracy or latency in the mono path.
- Zero impact on UTM / Lima / fixture tests.
- No new env vars, no new dependencies, no new ALSA aliases.

**Non-Goals:**

- Tuning AEC parameters (Phase 2 work, separate change).
- Running structured ERLE / SNR sweeps (Phase 1 work, separate change — tooling already shipped under `deploy/scripts/xvf_aec_measure.sh`).
- Exposing the residual metric over HTTP, Prometheus, or any pull surface — journald is sufficient for the diagnostic loop.
- Acting on the residual value (no auto-tuning, no threshold-based rescue logic).

## Decisions

### Decision 1 — Iterator API stays mono

`alsa_frames(device)` continues to yield `FRAME_SAMPLES`-sized int16 **mono** arrays. The downstream consumer (`run_loop`) is not touched.

The stereo handling lives entirely inside `alsa_frames`: PortAudio opens `channels=2` when hardware AEC is enabled, the callback copies L onto the existing queue (unchanged shape), and R is folded into a rolling RMS held in a small module-level state object.

**Alternative considered:** yield `(mono_frame, residual_rms)` tuples. Rejected — touches every test that stubs the iterator and ripples through the consumer for a metric that is logged on its own cadence, not per-frame.

### Decision 2 — Trigger on `RADIOBOX_WAKE_HARDWARE_AEC`

Reuse the existing flag instead of introducing a new `RADIOBOX_WAKE_STEREO_CAPTURE`. The flag is already true on every host that has an XVF3800 (the only hardware that exposes the residual on R) and false on every host that doesn't. A second flag would have a 100% correlation with the first, which is the dictionary definition of an avoidable knob.

**Alternative considered:** auto-detect by attempting `channels=2` and falling back. Rejected — slow, noisy in logs, and the existing flag is correct by construction.

### Decision 3 — Pass the flag to `alsa_frames`, not via global state

Add `hardware_aec: bool = False` as a keyword argument to `alsa_frames`. Callers (`run_loop` real path, satellite tests) pass it explicitly. The default `False` preserves all existing call sites that don't yet pass the kwarg.

**Alternative considered:** read `os.environ` inside `alsa_frames`. Rejected — config loading lives in `load_config`; reading env vars from a leaf function makes the function harder to test and breaks the single config surface.

### Decision 4 — Log cadence: every ~10 seconds, structured

Emit one `aec.residual rms_db=<value>` log line every 125 frames (125 × 80 ms = 10 s). Use the existing journald logger; format as a structured field so future grep / awk lines stay trivial.

Per-frame logging would flood journald (12.5 lines/sec). Per-minute would miss short transients (a 5-second loud burst would only land in one or two samples). 10 s is a reasonable compromise that lets a 30-second human walking-through-volume-steps experiment show four to five distinct levels.

**Alternative considered:** log only when RMS changes by > N dB. Rejected — adds threshold state, makes the log harder to read at a glance (gaps look like outages), no real-world bandwidth saving in journald.

### Decision 5 — Compute RMS in dBFS over the full 10 s window

Accumulate sum-of-squares and sample count across the window; on each window boundary compute `20 * log10(sqrt(mean_sq) / 32768)` and reset. dBFS keeps the number bounded (negative, with the noise floor near −80 to −90 dB) and is the same unit operators use to read mic levels in `alsamixer`.

A floor of `−120 dB` is applied when `mean_sq` is zero (e.g. true digital silence on the R channel) to avoid `log(0)`.

## Risks / Trade-offs

- [Risk: stereo opens fail on the XVF3800] → Mitigation: failure surfaces immediately at PortAudio open time; the existing top-level exception handler in `run_loop` already restarts capture. The kitchen Pi has been observed exposing 2-channel capture in `arecord -L` (memory: `project_hardware_respeaker_xvf3800.md`), so this is a low-probability regression rather than an unknown.
- [Risk: callback copy of R doubles the per-callback work] → Mitigation: a single `np.float64` accumulator update per callback is negligible at 16 kHz mono-equivalent throughput; no allocation in the callback path beyond what is already there.
- [Risk: test mocks for `alsa_frames` break] → Mitigation: the new kwarg has a `False` default, so positional / unnamed calls continue to work. Tests that pass it explicitly are the only ones that need a signature touch.
- [Trade-off: 10 s cadence loses sub-10s transients] → Accepted. The diagnostic loop is "play music at a fixed level, walk away, read the log five minutes later" — sub-10s resolution would be over-served. Phase 1 measurement tooling already exists for high-resolution analysis (`deploy/scripts/aec_analyse.py`).

## Open Questions

None. The change is small, isolated, and reversible (revert one Python file).
