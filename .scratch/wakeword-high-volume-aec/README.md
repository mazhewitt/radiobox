# Wake word detection fails at high playback volume — AEC not cancelling enough

Status: ready-for-human
Reported: 2026-05-26
Reporter: mazda

## Problem

At higher playback volumes the wake word stops responding reliably. The
XVF3800's on-chip AEC isn't cancelling enough of the speaker signal, so the
residual echo either masks the user's voice or confuses OpenWakeWord. The
system works fine at moderate volume; the failure mode is progressive — wake
gets flaky as volume increases and eventually stops firing altogether.

## Why this matters

The kitchen rig runs loud (Radio 4 while cooking, Spotify while hosting).
If wake only works at conversation volume the user has to walk over and
touch the phone to pause, which defeats the point.

## What we know

- The AEC reference path was calibrated at 70 ms via internal-mux
  cross-correlation (Phase 4 of `add-audio-tee-forwarder`). That
  measurement was done at moderate volume and passed the 2-hour soak.
- `AUDIO_MGR_SYS_DELAY = 12` (~10 ms) is the Seeed factory default and
  has **never been measured** against the actual deployed path. The
  daemon's 70 ms delay ring was calibrated *with* this value in place, so
  they stack: the chip adds ~10 ms of internal compensation on top of the
  daemon's pre-delay. Whether that 10 ms helps or hurts is unknown.
- `AUDIO_MGR_REF_GAIN = 8.0` scales the AEC reference to match the
  acoustic echo level. If the actual echo power at high volume exceeds
  what this gain predicts, the AEC under-cancels. This was never
  volume-swept — the current value is the Seeed factory default.
- `PP_AGCGAIN = 2.0` is also factory default.
- The A10 MkII W is a single-driver speaker. At high volumes it will
  introduce harmonic distortion that a linear AEC cannot model — the
  distortion products appear as uncancellable residual. This sets a
  hard ceiling on AEC effectiveness regardless of tuning.

## Plan

Measure first, tune second. The XVF3800 already gives us two channels
on its capture endpoint — L = AEC'd beamform (what the wake word sees),
R = AEC residuals (what the AEC couldn't cancel). We're currently
opening mono and throwing the R channel away. Step 0 is to stop
throwing it away.

### Phase 0 — Live AEC residual monitoring

The XVF3800's production mux already exposes AEC residuals on the R
capture channel. The wake word loop currently opens at 16 kHz mono
(ALSA's plug layer downmixes 2→1, discarding R). Change this to open
stereo on hardware-AEC hosts, feed L to OpenWakeWord as before, and
log the R channel's RMS energy periodically.

This gives continuous AEC visibility in journald with zero manual
measurement sessions — just play music at different volumes and watch
the log.

**Implementation:**

1. `alsa_frames()` — open with `channels=2` when `hardware_aec` is
   true. In the callback, put L channel on the existing queue (no
   interface change to the frame iterator). Compute rolling RMS of R
   channel and store in a module-level metric.
2. `run_loop()` — log `aec.residual rms_db=%.1f` every ~10 seconds
   (125 frames at 80 ms/frame). This goes to journald structured
   logging alongside the existing wake event stream.
3. Tests — existing mocks replace `alsa_frames` with lambdas that
   yield mono frames; these continue to work since the iterator
   interface doesn't change. Update mock signatures to accept the
   new keyword arg.

**What this tells us without any experiment:**

- At idle (no playback): residual sits at the ambient floor. The
  original guess was ~−80 dBFS (digital noise floor); the empirical
  baseline measured 2026-05-26 in the kitchen is **~−62 dB ±3 dB** —
  the XVF3800's R channel is not pure digital silence at idle, it
  picks up mic self-noise + room ambient (refrigerator, distant
  traffic, birds). Treat ~−62 dB as "AEC has nothing to do", not
  some abstract floor.
- Environmental transients (a passing car, a bird call) lift the
  10-second rolling RMS by 5–10 dB. Each volume level needs at
  least 6 samples (60 s) to separate AEC behaviour from ambient
  noise; report median + range, not a single value.
- The dynamic range available for "AEC under-cancelling" detection
  is therefore ~25 dB above baseline (~−60 dB → ~−35 dB where
  wake likely fails), not the ~60 dB the original prediction
  implied. Still very detectable, but tune expectations: a 20 dB
  rise from idle to volume 9 is a significant AEC leak, not a
  minor one.
- During a wake attempt: residual vs. L channel energy gives the
  effective SNR the wake word model is working with.

### Phase 0 baseline — 2026-05-26 kitchen Pi

Pink noise at −6 dBFS digital, played through `plug_tee` (audio-tee
daemon → dongle + XVF3800 AEC reference). 60 s steady-state per
volume level driven via resolver `/volume/host` HTTP. R-channel RMS
read from the new wakeword `aec.residual rms_db=...` journald
metric. Five to six 10 s windows per level after discarding the
first (volume-change transient); reported as median ± range.

| Volume (user-facing) | dongle absolute_percent | R-channel residual (dBFS) | Δ from idle | Δ per 20 % step |
|---:|---:|---:|---:|---:|
| idle | n/a | −65   ±3 (env. ambient) | — | — |
| 3 | 30 % | −44.2 ±0.2 | +21 | — |
| 5 | 50 % | −32.6 ±0.2 | +32 | +11.6 |
| 7 | 70 % | −20.6 ±0.1 | +44 | +12.0 |
| 9 | 90 % | − 8.1 ±0.1 | +57 | +12.5 |

**Interpretation:**

- **AEC under-cancellation dominates.** Residual climbs ~12 dB per
  20 % volume step. A perfectly functioning AEC would hold residual
  near the idle ambient ceiling regardless of volume. We are losing
  ~12 dB of cancellation per step, almost linearly — the
  `AUDIO_MGR_REF_GAIN=8.0` hypothesis from §2 above is the right
  first target. Try bumping it and re-running this exact sweep;
  expect a uniform N dB drop at every volume if the AEC filter is
  fine and just needs more reference gain.
- **Volume 9 residual = −8 dB ≈ normal speech level at the mic.**
  This is the mechanical cause of wake failure at high volume —
  OpenWakeWord is being asked to discriminate the user's voice
  against an echo of the same magnitude. SNR is roughly 0 dB.
- **Speaker non-linearity is *starting* to bite, but isn't dominant
  yet.** The Δ-per-step values rise 11.6 → 12.0 → 12.5 across the
  sweep. A purely linear filter underscaled by a constant would
  show flat Δ; the slight upward bend means distortion products are
  beginning to appear at the top, but the loss is still mostly
  linear. Most of the headroom is therefore in linear knobs
  (`REF_GAIN`, `SYS_DELAY`), not in NLP or hard caps.
- **Pink-noise + 10 s RMS hides timing/alignment errors entirely.**
  An adaptive AEC converges to steady-state regardless of small
  delay-alignment offsets given a stationary spectrum. To probe
  `AUDIO_MGR_SYS_DELAY` / `XVF_DELAY_MS` (the timing hypotheses)
  we need a transient-rich signal (sweep, chirps, or actual speech)
  AND a shorter analysis window than 10 s. That is Phase 1's job;
  the tooling under `deploy/scripts/xvf_aec_measure.sh` already
  generates the right signals.

### Phase 1 — Controlled measurement with known signals

Once Phase 0 is live, run a structured experiment on the Pi using
`deploy/scripts/xvf_aec_measure.sh`:

1. **Generate test signals** (`gen` command). Creates:
   - `speaker_pink_20s.wav` — pink noise for the system speakers
   - `speaker_sweep_20s.wav` — 100–4000 Hz sweep (reveals frequency-dependent AEC gaps)
   - `phone_ref.wav` — repeated 2.5 kHz chirps to play from a phone near the mic
2. **Copy `phone_ref.wav` to phone.**
3. **Run the automated sweep** (`sweep baseline 8`). Records 8 seconds at
   each of 0%, 30%, 50%, 70%, 90% dongle volume. At each level it
   captures both production mux (L=AEC'd output, R=AEC residuals) and
   raw mux (L=raw mic, R=far-end reference). Run this twice:
   - Once with **speaker only** (no phone) — isolates AEC residual energy.
   - Once with **speaker + phone chirps** — measures whether the phone
     signal is still detectable above the residual (simulates a user
     trying to wake).
4. **Analyse** with `deploy/scripts/aec_analyse.py`. Reports ERLE and
   phone-signal SNR at each volume. Key thresholds:
   - ERLE < 10 dB = AEC struggling
   - Phone SNR < 6 dB = wake word would have difficulty hearing a voice
5. **Record the numbers** in a comment on this issue. These are the
   baseline for all subsequent tuning.

### Phase 2 — Targeted tuning (one knob at a time, after Phase 0+1 baseline)

Based on baseline results, try the most promising knob first and
re-measure. Only change one parameter per run.

**Candidates in priority order:**

| Knob | Current | Rationale |
|------|---------|-----------|
| `AUDIO_MGR_REF_GAIN` | 8.0 | Most direct fix for under-cancellation at high volume. Try 12, 16, 20. If ERLE improves linearly with gain, the AEC filter is fine and just needs a louder reference. |
| `AUDIO_MGR_SYS_DELAY` | 12 | Never calibrated. Try 0 (since the daemon's 70 ms already handles alignment). If ERLE improves, the stacked delays were misaligned. |
| `XVF_DELAY_MS` (daemon) | 70 | If SYS_DELAY=0 helps, also try XVF_DELAY_MS=0 + SYS_DELAY=84 to see whether the chip's internal delay handling outperforms the daemon's ring buffer. |
| `PP_AGCGAIN` | 2.0 | Post-AEC gain. If the AEC'd signal is just too quiet (not that it's noisy), bumping AGC might help OpenWakeWord's confidence. |

For each parameter change:
1. Apply via `xvf_host` (live, no persist) or daemon env var restart.
2. Re-run the same sweep.
3. Compare ERLE and phone SNR to baseline.
4. If improved: persist via ansible defaults and re-deploy.
5. If no improvement or regression: revert and try the next candidate.

### Phase 3 — Determine the hard ceiling

After tuning, re-measure at the highest usable volume. If ERLE is still
poor, the limit is likely speaker distortion (non-linear). Options at
that point:
- Accept a maximum volume for reliable wake (document it).
- Explore the chip's NLP (Non-Linear Processing) parameters if XMOS
  exposes them — these model speaker distortion but add latency and
  can suppress the user's voice (double-talk sensitivity trade-off).
- Reduce the OpenWakeWord confidence threshold at high volume (risky —
  more false positives).

## Files

- `satellite/src/wakeword.py` — wake word loop (Phase 0: stereo capture + residual logging)
- `deploy/scripts/xvf_aec_measure.sh` — measurement orchestration (Phase 1, on Pi)
- `deploy/scripts/aec_analyse.py` — offline analysis (Phase 1, numpy, runs anywhere)
- `deploy/scripts/xvf_aec_calibrate.sh` — existing mux switching tool
- `deploy/ansible/roles/xvf3800_init/defaults/main.yml` — AEC parameter baseline

## Related

- `.scratch/xvf3800-tee-aec-reference-external-dac-playback/` — original tee architecture issue (resolved)
- `openspec/changes/add-audio-tee-forwarder/design.md` — D12 (AEC alignment), D13 (mono downmix)
- `.scratch/xvf3800-48khz-audio-fidelity/` — upstream 48 kHz firmware request (blocked on Seeed)
