# RESOLVED — PP_ECHOONOFF=0 preserves voice during music

Status: RESOLVED 2026-05-31
Validated: kitchen Pi, dongle Headphone at 91 % (109/120, −5.5 dB), Blur "Song 2"
including the loud "woo-hoo" hits — wake fires reliably and audio quality
stays full 48 kHz through the dongle path.

## The actual answer

`PP_ECHOONOFF=0` on the XVF3800.

The original framing in [README.md](./README.md) ("AEC not cancelling enough")
was the opposite of the real failure mode. The AEC was over-cancelling — its
post-process echo suppression layer was killing voice along with music during
double-talk.

## Evidence

5-preset capture sweep (script: `/tmp/aec_param_sweep.sh` on Pi; WAVs in
`/tmp/aec_diag/passC_*.wav` on laptop):

| Preset | Voice L peaks (4 events, dBFS) | Consistency | Min SNR |
|---|---|---|---|
| `baseline` (factory) | −17, −21, **−53, −52** | 35.9 dB | +10.7 |
| `dtsens12` (PP_DTSENSITIVE=12) | −12, **−45, −29, −52** | 39.8 dB | +11.5 |
| `nonlp` (PP_NLATTENONOFF=0) | **−42, −40, −50, −52** | 12.1 dB | +12.0 |
| **`noecho` (PP_ECHOONOFF=0)** | **−4, −12, −4, −7** | **7.6 dB** | **+24.0** |
| `bypass` (SHF_BYPASS=1, AEC off) | −16, −14, −19, −13 | 6.3 dB | +19.9 |

R (raw mic 0) was consistent at −8 to −15 dBFS across all events in all
presets, confirming the user spoke equal volume. The L variance was 100 %
post-processing.

**Reading:** at factory baseline 2 of 4 voice events get nuked to ~−52 dBFS
(model sees silence); at `PP_ECHOONOFF=0` all 4 events arrive clean at
−4 to −12 dBFS.

`bypass` also preserves voice but leaves all music in L (not
production-suitable); `noecho` keeps the AEC adaptive filter running so
music residual stays at ~−35 dBFS RMS during playback, well below voice.

## What was wrong with the earlier hypotheses

- [02-cancellation-depth-experiment.md](./02-cancellation-depth-experiment.md):
  the "dongle vs XVF PCM digital mismatch" hypothesis was falsified by C2's
  +34 dB cancellation at production settings. Correctly ruled out.
- [03-agc-clipping-diagnosis.md](./03-agc-clipping-diagnosis.md): the AGC
  clipping observation (voice peaks hitting 0 dBFS at PP_AGCGAIN=64) was
  real but happens only at the adaptive-AGC-converged-to-max state, which is
  itself a symptom of sustained quiet input. Once we tuned the chip and tested
  with active music, the AGC stayed at sensible values (~0.5–2) and clipping
  wasn't the production failure mode. The actual production failure was the
  post-process echo suppression killing voice — independent of AGC.

## Changes shipped

- Chip flash on kitchen Pi: `PP_ECHOONOFF=0` persisted via `save_configuration 1`
- Ansible role: [xvf3800_init/defaults/main.yml](../../deploy/ansible/roles/xvf3800_init/defaults/main.yml)
  baseline now includes `PP_ECHOONOFF: 0` with a comment explaining why
- Memory: [project_xvf3800_echoonoff_for_wake.md](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_xvf3800_echoonoff_for_wake.md)

## Diagnostic artefacts left on the Pi

- `/tmp/aec_param_sweep.sh` — preset sweep capture script (used to validate)
- `/tmp/aec_capture_agc.sh` — earlier AGC sweep (largely superseded; keep for reference)
- `/tmp/aec_capture.sh` — early voice-capture script (superseded)
- `/tmp/aec_recover.sh` — chip+services recovery script (worth keeping)
- `/tmp/aec_passB_agc*.wav`, `/tmp/aec_passC_*.wav` — capture WAVs

Safe to garbage-collect these whenever; the role baseline is the source of truth
going forward.

## What this does NOT fix

- Sometimes wake fires but the LLM dispatch returns HTTP 500 with "model did
  not pick any tool — replied with prose" or HTTP 400 validation errors.
  Separate issue on the orchestrator / LLM side. Track separately if it
  reproduces.
- USB re-enumeration resets XVF PCM left to UAC default 37/60 (right stays
  at 60). The role re-applies on deploy but a chip REBOOT or replug mid-flight
  drops it. The role README has a TODO for a udev rule keyed off the XVF VID/PID.
- Wake confidence threshold remains at 0.50 (`wake_confidence` in
  [group_vars/all.yml:98](../../deploy/ansible/inventory/group_vars/all.yml#L98)).
  With `PP_ECHOONOFF=0` we no longer need to lower it — voice peaks high enough
  that model scores cluster well above 0.50 (observed live: 0.7–0.98 range).
