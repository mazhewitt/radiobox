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

Measure first, tune second. Get baseline ERLE numbers at each volume
level before changing any parameters, so we can see what's actually
happening and whether tuning helps.

### Phase 1 — Baseline measurement

On the Pi, using `deploy/scripts/xvf_aec_measure.sh`:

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

### Phase 2 — Targeted tuning (one knob at a time)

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

- `deploy/scripts/xvf_aec_measure.sh` — measurement orchestration (on Pi)
- `deploy/scripts/aec_analyse.py` — offline analysis (numpy, runs anywhere)
- `deploy/scripts/xvf_aec_calibrate.sh` — existing mux switching tool
- `deploy/ansible/roles/xvf3800_init/defaults/main.yml` — AEC parameter baseline

## Related

- `.scratch/xvf3800-tee-aec-reference-external-dac-playback/` — original tee architecture issue (resolved)
- `openspec/changes/add-audio-tee-forwarder/design.md` — D12 (AEC alignment), D13 (mono downmix)
- `.scratch/xvf3800-48khz-audio-fidelity/` — upstream 48 kHz firmware request (blocked on Seeed)
