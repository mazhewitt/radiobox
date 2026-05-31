# Cancellation-depth experiment — does the dongle volume / XVF reference mismatch explain the high-volume AEC failure?

Status: ready-for-human (procedure to run on the Pi)

## Hypothesis

AEC quality is governed by the ratio `acoustic_echo_level / digital_reference_level`. Today the dongle `Headphone` mixer scales only the numerator; the XVF PCM mixer (numid=5/6) scales only the denominator and is pinned at 100%. As `Headphone` rises, the ratio drifts away from whatever the AEC converged on and residual climbs.

Falsification: if we scale **both** mixers in lockstep and residual still climbs, the cause is downstream (mic preamp saturation, A10/speaker nonlinearity at high SPL, or AEC adaptation lockup), not the digital mismatch.

## Measurement: pipeline cancellation depth in dB

Single XVF capture exposes two taps simultaneously:

| USB channel | XVF tap | What it represents |
|---|---|---|
| L | `MUX_USER_CHOSEN_CHANNELS` source 0 | Fully post-processed mono — what wakeword/ASR sees |
| R | `MUX_MICS_W_GAIN` source 0 | Mic 0 after `AUDIO_MGR_MIC_GAIN`, pre-SHF (pre-beamform, pre-AEC) — the acoustic echo as the chip sees it |

Pipeline cancellation depth (dB) = `20 · log10(R_rms / L_rms)`.

Stimulus-independent: louder source raises both numerator and denominator, so we can compare across conditions without keeping the source amplitude identical run-to-run.

There is no stock-firmware tap that exposes "post-beamform, pre-AEC" cleanly — beamform and AEC live together inside the SHF block. `MUX_MICS_W_GAIN` is the closest input-side tap and has the bonus that visible clipping in the waveform pins mic-side saturation as the failure if it ever appears.

## Setup (one-time, ~5 min)

1. **Stimulus** — pick a steady source and leave it running the whole session. R4 News (predictable speech band) or R1 (steady music). Don't pause/seek between conditions.

2. **Mic position** — don't move the XVF between runs.

3. **Pin the chip-side parameters we are NOT testing:**
   ```bash
   ssh radiobox-pi
   sudo xvf_host AUDIO_MGR_MIC_GAIN 90
   sudo xvf_host AUDIO_MGR_REF_GAIN 8.0
   sudo xvf_host AUDIO_MGR_SYS_DELAY 12
   ```

4. **Reconfigure output channel routing for the run.** Default has L=processed, R=AEC residual on mic 3. We want L=processed, R=raw-with-gain on mic 0:
   ```bash
   sudo xvf_host AUDIO_MGR_OP_L 8 0      # MUX_USER_CHOSEN_CHANNELS source 0
   sudo xvf_host AUDIO_MGR_OP_R 3 0      # MUX_MICS_W_GAIN          source 0
   # Verify:
   sudo xvf_host AUDIO_MGR_OP_L          # → AUDIO_MGR_OP_L MUX_USER_CHOSEN_CHANNELS[8] 0
   sudo xvf_host AUDIO_MGR_OP_R          # → AUDIO_MGR_OP_R MUX_MICS_W_GAIN[3] 0
   ```
   Full MUX category enum (probed 2026-05-31):
   ```
   0  MUX_SILENCE              7  MUX_AEC_RESIDUALS
   1  MUX_RAW_MICS             8  MUX_USER_CHOSEN_CHANNELS
   2  MUX_UNPACKED_MICS        9  MUX_ALL_USER_CHANNELS
   3  MUX_MICS_W_GAIN         10  MUX_FAR_END_NATIVE
   4  MUX_FAR_END             11  MUX_DELAYED_MICS
   5  MUX_FAR_END_SYSDELAY    12  MUX_FAR_END_W_GAIN
   6  MUX_PROCESSED_MICS
   ```

   Do **not** `save_configuration 1` — we want this routing to disappear on the next replug so production goes back to (L=processed, R=AEC residual). Restore explicitly at cleanup.

   **Avoid the rapid-fire probe pattern** (`for n in 0..15; do xvf_host AUDIO_MGR_OP_R $n 0; done` with no sleep) that was used to derive the enum above — it jammed the chip's control servicer (`error 68, SERVICER_QUEUE_FULL`) and required a `xvf_host REBOOT` + xvf3800_init re-run to recover. Single set commands with at least ~200 ms between them are fine.

5. **Capture helper** (on the Pi):
   ```bash
   capture_depth() {
     local label=$1
     local wav=/tmp/aec_${label}.wav
     arecord -D plug_XVF3800 -c 2 -r 16000 -f S16_LE -d 10 "$wav" 2>/dev/null
     sox "$wav" /tmp/_L.wav remix 1
     sox "$wav" /tmp/_R.wav remix 2
     local L=$(sox /tmp/_L.wav -n stat 2>&1 | awk '/RMS\s+amplitude/ {print $3}')
     local R=$(sox /tmp/_R.wav -n stat 2>&1 | awk '/RMS\s+amplitude/ {print $3}')
     local depth=$(python3 -c "import math; print(f'{20*math.log10($R/$L):+.1f}')")
     local L_peak=$(sox /tmp/_L.wav -n stat 2>&1 | awk '/Maximum amplitude/ {print $3}')
     local R_peak=$(sox /tmp/_R.wav -n stat 2>&1 | awk '/Maximum amplitude/ {print $3}')
     echo "$label  L_rms=$L  R_rms=$R  depth=${depth}dB  L_peak=$L_peak  R_peak=$R_peak"
   }
   ```

## The grid

Settle 15 s between conditions (AEC convergence), then 10 s capture. Run in this order — random order risks one condition's converged filter masking the next.

| # | Dongle `Headphone` | XVF `numid=5/6` | Acoustic SPL | Ref/echo ratio | Predicted depth |
|---|---|---|---|---|---|
| C1 | 50% | 100% | low | mismatched (familiar) | high (e.g. ≥20 dB) — known good |
| C2 | 70% | 100% | high | mismatched | low (≤10 dB) — known bad |
| **C3** | **70%** | **70%** | **high** | **matched** | **back to high if hypothesis right** |
| C4 | 50% | 70% | low | matched | high (matched ratio at low SPL) |
| C5 | 90% | 90% | very high | matched | high if pure-ratio; low if SPL nonlinearity dominates |

Per condition:
```bash
amixer -D hw:CARD=Dongle sset Headphone <H>%
amixer -c Array cset numid=5 <X>; amixer -c Array cset numid=6 <X>
sleep 15
capture_depth C3   # etc
```

Also save the raw WAVs (`/tmp/aec_*.wav`) so peak/clipping inspection is possible after the fact.

## Decision matrix

| Outcome | Interpretation | Next step |
|---|---|---|
| C3 and C4 ≈ C1 depth; C2 much lower | **Hypothesis proven.** Pure digital mismatch. | Implement: daemon scales XVF write by same factor as dongle `Headphone` (preserves headroom; AEC sees matched ratio). Open as OpenSpec change. |
| C3 ≈ C1; C5 drops sharply | Hypothesis holds but secondary SPL effect past ~80%. | Same fix + cap user-facing volume at level 8 in the [http/playback.rs](../../crates/radiobox-orchestrator/src/http/playback.rs) level-to-percent table. |
| C3 still poor; C2 still poor | Hypothesis wrong. Not a digital mismatch. | Inspect R-channel waveform — flat-topped peaks = mic preamp clipping (drop `AUDIO_MGR_MIC_GAIN`). Clean R but bleeding L = AEC adaptation/SPL issue. Try `SHF_BYPASS=1` + replay to see raw beamform-only output. |
| All conditions show poor depth | Chip in stuck state. | Power-cycle the XVF (replug USB), re-apply baseline, re-run. |

## Cleanup

```bash
amixer -c Array cset numid=5 100
amixer -c Array cset numid=6 100
amixer -D hw:CARD=Dongle sset Headphone 73    # family comfort
sudo xvf_host AUDIO_MGR_OP_L 8 0              # restore default
sudo xvf_host AUDIO_MGR_OP_R 7 3              # MUX_AEC_RESIDUALS source 3
```

(Output routing is volatile — it resets on chip power-cycle anyway. The explicit restore is just so the next `make deploy-pi` re-application starts from a known place.)

## Budget

~15 minutes wall-clock: 5 conditions × ~30 s + setup + 5 min for the MUX_MICS_W_GAIN category index lookup.

## Why "raw beamformed" wasn't quite achievable

The user asked for raw-beamformed vs. fully-processed. The stock XVF3800 firmware doesn't expose a "post-beamform, pre-AEC" MUX tap — beamform and AEC are co-located inside the SHF (Speech and Hearing Front-end) block. `MUX_MICS_W_GAIN` (per-mic, pre-SHF, with input gain) is the closest substitute on the input side, and it has the property that the AEC's job is to suppress its content (modulo beamform spatial selection). Cancellation depth measured this way is "full-pipeline echo suppression" rather than "pure AEC depth", but for the hypothesis under test (digital ref/echo mismatch) the discrimination is identical.
