# Wake word detection fails at high playback volume — AEC not cancelling enough

Status: RESOLVED 2026-05-31 — see [04-resolved-PP_ECHOONOFF.md](./04-resolved-PP_ECHOONOFF.md).
The "not cancelling enough" framing was the opposite of the truth: the
post-process echo suppression layer was *over*-cancelling and killing voice
during double-talk. Fix is `PP_ECHOONOFF=0` (shipped in the xvf3800_init role
baseline and persisted to chip flash).

Original status: ready-for-human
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

### Phase 1 results — 2026-05-26 kitchen Pi

Phase 1 ran four tests via `phase1_sweep.sh` (in this folder) plus a
follow-up matched-pair wake test where the user spoke the wake phrase
over Spotify playback at three volume levels. All recordings landed in
`phase1_sweep/`.

#### Test 1 — click alignment

10-click train (200 ms intervals) played via `plug_tee` at vol 70,
production mux recorded into `clicks_vol70_prod.wav`. L (AEC'd output)
channel showed essentially clean cancellation — only one weak click
visible at the very end, peak −44 dBFS. R (residual signal) channel
showed clicks at 200 ms spacing as expected.

**Conclusion: AEC reference alignment is fine.** If alignment were off
by N ms, clicks would leak through L with that offset; they don't.
`AUDIO_MGR_SYS_DELAY` tuning is **not** the right Phase 2 move.

#### Test 2 — ERLE sweep with pink noise (4 volumes × prod+raw mux)

Recordings in `phase1_sweep/erle_vol{30,50,70,90}_{prod,raw}.wav`.
Reproduces the Phase 0 finding via WAV capture rather than live log
sampling: residual climbs ~12 dB per 20 % volume step.

**`aec_analyse.py` has a calibration bug**, surfaced here. Its formula
`ERLE = 20*log10(raw_mic / aec_output)` assumes both paths have the
same gain — they don't. The production path (raw mic → mic preamp +90
gain → beamform sum → AEC → AGC) adds roughly +45 dB the raw mux
capture lacks. Result: the script reports impossibly-negative ERLE at
every volume. Fix: add an idle-baseline calibration step (record both
muxes at silence) to compute the path-gain offset, then subtract it
from per-volume ERLE. Workaround for this session: infer the offset
empirically (~+45 dB from implausibly-quiet raw mic readings),
corrected ERLE comes out around +20 dB at vol 30 falling to ~0 dB by
vol 90 — consistent with Phase 0.

#### Test 3 — pink noise + Chat 50 chirp SNR

Recorded `snr_vol90_prod.wav` but not deeply analysed. The Chat 50 at
its default mixer level (PCM 11/24 = −1 dB) was inaudible against the
vol 90 pink noise. Test only useful after Chat 50 calibration, which
turned out to be a dead end (see Test 4).

#### Test 4 — wake detection with Chat 50 as near-end source

Initial run: Chat 50 (PCM 24/24 = +12 dB, max) playing the wake WAV
into a quiet room — wake fired with confidence 0.951 (which
inadvertently started Radio 4 via the "play radio 4" content of the
fixture). With pink noise underneath at vol 90 and PCM at default,
operator described Chat 50 as "barely audible to focused listening" —
even at hardware max, the Chat 50 cannot reach conversational SPL. It
is **not viable as an automated near-end source** for the
high-volume failure scenario.

#### Pivot: user-spoken matched-pair test (Spotify, vol 50/70/90)

The realistic test the operator actually wanted. Same Spotify track
from the start, user speaks "Hey Jarvis stop playing" at ~5–6 s in,
twice per volume:
- Pass 1: wakeword running, journal captures wake event + confidence
- Pass 2: wakeword stopped, 20 s production-mux recording for Audacity
  inspection (`wake_capture_vol{50,70,90}.wav`)

| Volume | Wake fired? | Confidence | VAD speech ms | Dispatch | Capture peak (L / R dBFS) | Audacity |
|---:|:---|---:|---:|:---|---:|:---|
| 50 | NO  | —     | —   | —                  | −1.5 / −2.9   | clean |
| 70 | YES | 0.777 | 608 | OK — music stopped | 0.0 / −1.5    | **clipping L** |
| 90 | YES | 0.596 | 288 | LLM rejected (ASR garbled) | 0.0 / 0.0 | **both clipping** |

The orchestrator's response at vol 90 was literally:
> "I cannot fulfill this request as it does not contain a clear command"

That's the real-world cascade failure: clipping garbles the user's
voice → ASR transcribes nonsense → LLM rejects unclear intent → music
doesn't stop. **The user-facing symptom "wake fails at high volume" is
mostly downstream of input clipping**, not AEC under-cancellation per
se.

#### Side finding: BBC vs Spotify level mismatch

A music-source sweep (BBC Radio 1 via orchestrator) earlier produced
residuals stuck at the ambient floor (−60 to −48 dB) across all
volumes — initially suggesting the AEC handles music dramatically
better than pink noise. The Spotify wake-test at vol 50 produced
residuals of −33 dB, much closer to pink-noise readings at the same
volume control setting. So **the BBC Tier 2 playback path is
substantially quieter** than Spotify's librespot path at the same
`/volume/host` setting. Loudness comparisons across content types
require source-level normalisation before they're meaningful.

#### Chip state at end of session (live query)

| Parameter | Current | Baseline | Notes |
|:---|---:|---:|:---|
| ALSA `PCM Playback` (card Array) | 37/60 = −23 dB | unknown (Seeed default?) | Attenuates the AEC reference by 23 dB before the chip's AEC sees it |
| `AUDIO_MGR_REF_GAIN` | 8 | 8 (Seeed) | Probably ×8 linear = +18 dB internal compensation; net reference is ~5 dB below playback chain |
| `AUDIO_MGR_MIC_GAIN` | 90 | 90 (Seeed) | Mic preamp; potential contributor to input clipping at loud speaker SPL |
| `PP_AGCGAIN` | 4.33 | 2.0 (Ansible default) | **Auto-drifted upward from baseline** (doubled). Post-AEC gain; likely the proximate cause of L-channel clipping when speaker is loud |
| `AUDIO_MGR_SYS_DELAY` | 12 | 12 (Seeed) | Unchanged; alignment test (Test 1) confirms this is fine |

#### Reframed Phase 2 candidates (revised priority)

The original Phase 0 framing put REF_GAIN as the prime suspect (AEC
under-scales reference for high-volume echo). Phase 1's clipping
finding moves REF_GAIN down the list — the proximate cause is gain
stages saturating the path BEFORE the AEC has clean signal to work
on. Revised priority:

| Knob | Current | Try | Why first |
|:---|---:|---:|:---|
| ALSA `PCM Playback` (Array) | 37/60 (62 %) | 60/60 (100 %) | Send reference at full digital level so AEC's prediction matches what was actually sent to the speaker. Cheapest, most reversible. Forces REF_GAIN re-tune. |
| `PP_AGCGAIN` | 4.33 (drifted) | pin to 1.0–1.5 | Stop post-AEC AGC pushing the clean voice path into clipping. Directly addresses the L-channel clipping in Test 4. |
| `AUDIO_MGR_MIC_GAIN` | 90 | 50–60 | Reduce mic preamp so loud acoustic input doesn't saturate input. Trade-off: quietly-spoken users get lower SNR. Test with the same matched-pair protocol. |
| `AUDIO_MGR_REF_GAIN` | 8 | re-tune after PCM bump | Once PCM is 100 %, REF_GAIN compensates only for speaker-chain gain, not for the ALSA attenuation. |

**Regression metric for Phase 2**: re-run the matched-pair Spotify
test at vol 50/70/90. Success = all three volumes produce wake event
+ clean VAD capture + dispatchable ASR + no clipping in production-mux
WAVs (peak ≤ −3 dBFS at every level).

#### Hypotheses that survived Phase 1, and those that didn't

```
   Hypothesis                            Verdict after Phase 1
   ───────────────────────────────────   ────────────────────────────────
   1. Linear AEC under-cancellation      DEMOTED — pink-noise data was
      (REF_GAIN too low)                  partly clipping artefact, not
                                          pure AEC leak
   2. Delay/alignment drift              REFUTED — click test clean at
      (SYS_DELAY / XVF_DELAY)             vol 70; no measurable offset
   3. Speaker non-linearity              STILL OPEN — speakers may
      (hard ceiling)                      still distort at vol 90, but
                                          we can't see it under the
                                          input clipping
   4. Input clipping (capture path       NEW PRIMARY HYPOTHESIS —
      saturates before AEC)               directly observed in Test 4
                                          WAVs at vol 70 and 90
   5. Post-wake VAD/ASR failure          CONTRIBUTING — at vol 90 wake
                                          fired but downstream pipeline
                                          couldn't recover
```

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
