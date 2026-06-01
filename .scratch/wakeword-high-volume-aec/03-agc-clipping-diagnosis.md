# AGC clipping is the real failure mode, not under-cancelling AEC

Status: ready-for-human (next-step script proposed, not yet run)
Investigated: 2026-05-31

## TL;DR

Wakeword fails during music playback because the XVF3800's **post-process
adaptive AGC** clips and/or compresses voice unpredictably — not because
the AEC is leaking music. The AEC is doing its job. The `PP_AGCGAIN=64`
seen on the live Pi is **the AGC's converged adaptive state**, not a
config value. The fix path is to disable the adaptive AGC (`PP_AGCONOFF=0`)
or properly tune it via `PP_AGCDESIREDLEVEL` instead of writing
`PP_AGCGAIN` directly.

## Symptom (refined from README)

- User-facing volume 8/10 → ~68 dB SPL at 2 m via dongle → A10 amp
- Wakeword silent with music on; works fine with music off
- Original guess in [README.md](./README.md) was "AEC under-cancelling"

## Diagnostic flow

### Step 1 — cancellation-depth grid disproved the digital-mismatch hypothesis

Ran the 5-condition grid from
[02-cancellation-depth-experiment.md](./02-cancellation-depth-experiment.md)
with R routed to raw mic 0 (`MUX_MICS_W_GAIN[3] 0`) and L to fully-processed
mono (`MUX_USER_CHOSEN_CHANNELS[8] 0`):

| | Dongle | XVF PCM | L_rms | R_rms | depth |
|---|---|---|---|---|---|
| C1 | 50% | 100% | 0.000202 | 0.002434 | +21.6 dB |
| C2 | 70% | 100% | 0.000206 | 0.010287 | +34.0 dB |
| C3 | 70% | 70%  | 0.019505 | 0.010828 | −5.1 dB |
| C4 | 50% | 70%  | 0.001997 | 0.003641 | +5.2 dB |
| C5 | 90% | 90%  | 0.048672 | 0.044365 | −0.8 dB |

C2 is the production setting — AEC at +34 dB is excellent. Dropping XVF PCM
(C3/C4/C5) starves the AEC reference and makes things worse, falsifying the
"match dongle to XVF PCM" hypothesis.

So at production (XVF=100%, dongle 70%) the AEC echo path is fine. The
wakeword problem is downstream of AEC.

### Step 2 — capturing during voice + music revealed clipping

Pass A (PP_AGCGAIN=64 baseline at runtime) — 25 s WAV with 4× "Hey Jarvis"
prompts during music:

- L_peak (whole-file) = **+0.0 dBFS** (literal full-scale clipping)
- R_peak (raw mic) = −11.6 dBFS (plenty of headroom)

Voice events hit the digital ceiling. Wakeword model is trained on clean
voice; square-clipped "Hey Jarvis" doesn't match. *Not* an echo-bleed
problem.

Captures saved at `/tmp/aec_diag/passA2_*.wav` on the laptop. Listen to
`passA2_L_processed.wav` for the audible distortion.

### Step 3 — PP_AGCGAIN sweep showed it isn't a fixed gain knob

| AGC | L peak | L rms | Clip samples | Consistency |
|---|---|---|---|---|
| 64 (broken) | 0.0 dBFS | −23.4 | many | distorted |
| 10 | 0.0 dBFS | −25.0 | 389 (0.10%) | 1/4 events clipped |
| 4 | −8.7 dBFS | −44.4 | 0 | events 1+2 loud, 3+4 clamped 13–21 dB lower |
| 2 | −14.6 dBFS | −46.7 | 0 | consistent ±4 dB but quiet |

The AGC-compression pattern at AGC=4 (loud-then-clamp) is the smoking gun —
the controller is adaptive. R (raw mic) was consistent across all four
voice events; only L varied wildly. That's the AGC reducing gain after
the first loud bursts and not releasing fast enough.

User live-tested at AGC=2 and AGC=10 — both inconsistent. Two successful
wake detections did fire (`confidence=0.878` and `0.952`, threshold 0.50)
during the AGC=10 run, confirming the wake model *can* trigger; success
rate is the issue.

## The XMOS docs explain the trap

Per [XMOS XVF3800 v3.2.1 — Tuning the Application](https://www.xmos.com/documentation/XM-014888-PC/html/modules/fwk_xvf/doc/user_guide/04_tuning_the_application.html):

The AGC is controlled by **four** parameters, not one:

| Param | Default | Meaning |
|---|---|---|
| `PP_AGCONOFF` | on | Enable/disable adaptive AGC |
| `PP_AGCGAIN` | 2.0 | **Read**: current converged gain. **Write**: re-seed; AGC then adapts away |
| `PP_AGCMAXGAIN` | 64.0 | Ceiling the adaptive controller can wander to |
| `PP_AGCDESIREDLEVEL` | — | Target output level the AGC chases |

The recommended workflow is: tune `PP_AGCDESIREDLEVEL`, let `PP_AGCGAIN`
reconverge, **then** record the stable PP_AGCGAIN and set it as the
product default. Writing `PP_AGCGAIN` directly is fighting the
controller.

The `PP_AGCGAIN=64` we observed on the Pi is exactly the `PP_AGCMAXGAIN`
default — the AGC had pinned to its ceiling, likely after sustained quiet
input let it wind all the way up. Subsequent loud voice bursts then
clipped against the gain it had wound up to.

The role's [defaults/main.yml](../../deploy/ansible/roles/xvf3800_init/defaults/main.yml#L34)
only manages `PP_AGCGAIN: 2.0`; the other three are unmanaged and stay
at their factory values, which means the adaptive controller is free to
drift.

## Next-step proposal

### Option A — disable adaptive AGC, fixed gain (preferred for first test)

```bash
sudo xvf_host PP_AGCONOFF 0       # disable adaptive AGC
sudo xvf_host PP_AGCGAIN 8        # fixed gain, conservative starting point
sudo systemctl restart radiobox-wakeword
# music on at vol 8, try "Hey Jarvis" 5× to gauge consistency
# revert: sudo xvf_host PP_AGCONOFF 1 ; sudo xvf_host PP_AGCGAIN 2 ; restart wakeword
```

If consistent, sweep fixed gain values (4, 8, 12, 16) for the largest
that keeps voice below clip on the loudest expected input. Codify
`PP_AGCONOFF: 0` and the chosen gain in
[xvf3800_init/defaults/main.yml](../../deploy/ansible/roles/xvf3800_init/defaults/main.yml).

### Option B — use the AGC properly via PP_AGCDESIREDLEVEL

Per docs: pick a desired output level, let the controller converge, read
back PP_AGCGAIN, persist as default. More finicky; only worth doing if
Option A turns out to leave us amplitude-limited.

### Option C (independent, additive) — give the wake model headroom

Lower `wake_confidence` from 0.50 to 0.30–0.40. Source of truth:
[deploy/ansible/inventory/group_vars/all.yml:98](../../deploy/ansible/inventory/group_vars/all.yml#L98)
or override per-host in `host_vars/radiobox-pi.yml`. Env var consumed by
the satellite is `RADIOBOX_WAKE_CONFIDENCE`. Trade-off: false-wake rate
rises. Useful as a temporary measure while Options A/B are validated.

## Artefacts

- Capture scripts on the Pi: `/tmp/aec_capture.sh`, `/tmp/aec_capture_agc.sh`
- WAVs on laptop: `/tmp/aec_diag/passA.wav`, `passA2.wav`,
  `passB_agc{2,4,10}.wav` plus split-channel mono versions
- Memory: [project_xvf3800_pp_agcgain.md](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_xvf3800_pp_agcgain.md)
  and [feedback_interactive_scripts_user_runs.md](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_interactive_scripts_user_runs.md)

## Open questions

- Does `PP_AGCONOFF=0` actually flatten the chain to (raw mic × PP_AGCGAIN),
  or are there other dynamic stages downstream (noise suppression, limiter)
  that would still vary? Probe with `xvf_host -l` for `PP_*` and `NS_*` entries.
- Once the right config is found, does it need `save_configuration 1` to
  persist across replug, or do we just re-apply via the role on every deploy?
  PP_* params are likely flash-persistable; the volatile one is the PCM
  playback level (numid=5/6) per the role comments.
- The role's `PP_AGCGAIN: 2.0` default was effectively a no-op (adaptive
  AGC reconverges away from it). Worth removing once we settle on the
  real config so the file accurately reflects what's enforced.
