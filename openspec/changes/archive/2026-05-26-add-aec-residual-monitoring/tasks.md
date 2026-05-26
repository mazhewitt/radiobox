## 1. Residual RMS plumbing (satellite, TDD red)

- [x] 1.1 Add a failing satellite unit test that drives `alsa_frames(..., hardware_aec=True)` against a fake `sounddevice.InputStream` yielding stereo int16 frames (L = wake-word fixture, R = synthetic −20 dBFS sine) and asserts that the iterator yields only L (mono frames, unchanged shape) AND that a module-level accessor reports an R-channel RMS within ±1 dB of −20 dBFS.
- [x] 1.2 Add a failing satellite unit test for the mono path: `alsa_frames(..., hardware_aec=False)` MUST open the stream with `channels=1` and the residual accessor MUST report a sentinel "no residual data" state (no metric ever emitted).
- [x] 1.3 Add a failing satellite unit test for the dBFS floor: when all R-channel samples in a window are zero, the reported value is the documented floor (e.g. −120 dB) and `log(0)` is never reached.

## 2. Residual RMS plumbing (satellite, TDD green)

- [x] 2.1 In `satellite/src/wakeword.py`, add `hardware_aec: bool = False` to `alsa_frames`; when true, open the `sd.InputStream` with `channels=2`.
- [x] 2.2 In the PortAudio callback, copy `indata[:, 0]` onto the existing queue (unchanged) AND fold `indata[:, 1]` into a rolling sum-of-squares + sample-count accumulator held in a small module-level state object.
- [x] 2.3 Implement a `residual_rms_dbfs()` accessor that computes `20 * log10(sqrt(mean_sq) / 32768)` over the accumulated window, applies the documented floor on zero, and resets the accumulator.
- [x] 2.4 Run the tests from §1 — all three MUST pass.

## 3. Periodic journald emission (satellite)

- [x] 3.1 Add a failing satellite unit test that runs `run_loop` against a fake `alsa_frames` for ~125 frames with `hardware_aec=True` and asserts exactly one `aec.residual rms_db=...` log record was emitted with a numeric `rms_db` field.
- [x] 3.2 Add a failing satellite unit test that the same run with `hardware_aec=False` emits zero `aec.residual` log records.
- [x] 3.3 In `run_loop`, increment a frame counter; every 125 frames (~10 s at 80 ms/frame), call `residual_rms_dbfs()` and emit `LOG.info("aec.residual rms_db=%.1f", value)` only when residual data is available.
- [x] 3.4 Run the tests from §3 — both MUST pass.

## 4. Caller wiring (satellite)

- [x] 4.1 In `run_loop`, pass `hardware_aec=cfg.hardware_aec` through to `alsa_frames`.
- [x] 4.2 Update any existing satellite tests that stub `alsa_frames` to accept the new keyword argument (default `False`); confirm no behavioural test for the mono path changes assertions.
- [x] 4.3 Run the full satellite test suite (`pytest satellite`) — all tests MUST pass.

## 5. Pi deployment + soak (satellite)

- [x] 5.1 `make deploy-pi` (image tag bumped per `feedback_image_tag_pinned_in_group_vars` since this is a satellite container change). _Done 2026-05-26 — dirty-suffix triggered automatic rebuild; pinning the literal in `pi.yml` not required (memory note applied only to `laptop_vms.yml`). Tag: `v1.0.0-f3e49bd-dirty-1779796121`._
- [x] 5.2 On the Pi, confirm `journalctl -u radiobox-wakeword.service | grep aec.residual` produces a fresh line within ~15 s of service start, with `rms_db` near the noise floor while no audio is playing. _Done 2026-05-26 — first line at +10 s after capture-device open; cadence exact at 10 s; idle `rms_db ≈ −41 dB` (notably higher than the scratch README's predicted −80 dB floor — flag for the soak analysis)._
- [x] 5.3 Play steady-state pink noise via `play_radio4` (or equivalent) at user-facing volume 3, 5, 7, 9 for ~60 s each; capture the `aec.residual` lines for each level and record the values in a note on `.scratch/wakeword-high-volume-aec/README.md` under a new "Phase 0 baseline" section. This becomes the input dataset for Phase 1 / Phase 2 decisions. _Done 2026-05-26 — sox pink noise at −6 dBFS through `plug_tee`, volumes driven via resolver `/volume/host`. Residual climbs ~12 dB per 20 % volume step, almost linearly; at vol 9 residual = −8 dB ≈ speech level (explains wake failure). Slight upward bend in Δ-per-step hints at speaker non-linearity starting at the top, but mostly linear → REF_GAIN is the right first knob. Full table + interpretation in scratch README "Phase 0 baseline" section._
- [x] 5.4 Confirm wake word still fires for a calibration phrase at volume 3 (control condition) — i.e. residual logging has not regressed detection on the previously-working path. _Done 2026-05-26 — `hey_jarvis` triggered at confidence 0.951; dispatch returned HTTP 200; accumulator-reset-at-wake (critic-driven fix) verified working in production (next residual line landed ~10 s post-wake on a fresh window)._
