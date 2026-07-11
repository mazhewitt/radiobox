# Detector config hardening: patience, pre-trigger VAD, noise suppression

Status: ready-for-agent

## Problem

The wake detector fires on a **single 80 ms frame** crossing the confidence
gate (`satellite/src/wakeword.py`, `run_loop`: `scores = model.predict(frame);
if best_score < cfg.confidence: continue`), and the model is constructed bare
(`Model(wakeword_models=[cfg.model_name])`). All of OpenWakeWord's built-in
false-positive defences are off. Result: ~5.9 false wakes/day (43 % of all
activations), including a 02:00–06:00 cluster (~38 over 26 days) with
`vad_speech_ms: 0` — transient/mechanical noise triggering at high confidence
when nobody is speaking.

Raising the gate is not the fix: AUC of confidence as a true/false separator
is 0.639. At 0.78 we'd lose ~10 % of real wakes to block only ~19 % of false
ones (sweep table in the 2026-07-11 analysis).

## Proposed change (three independent knobs, all env-gated)

1. **Patience** — require N consecutive frames above the gate before firing
   (`model.predict(frame, patience={...})`, openwakeword ≥0.6). A real
   "hey jarvis" holds a high score across frames; a click/thud spike often
   doesn't. Costs N×80 ms wake latency — start with N=2–3. ⚠ Interacts with
   `.scratch/openwakeword-late-fire-tuning/` (late fires already lose command
   audio; patience adds delay — the preroll buffer absorbs it, verify with
   the fixture e2e).
2. **Pre-trigger VAD gate** — `Model(vad_threshold=0.5)` runs Silero VAD
   inside the detector; no wake fires without speech-like audio. This is the
   knob aimed squarely at the overnight cluster. Note we already run Silero
   *post*-wake (capture endpointing); this moves a check *before* the trigger.
3. **Speex noise suppression** — `Model(enable_speex_noise_suppression=True)`,
   Linux-only (fine: Pi + dev VM containers are Linux). Helps steady
   mechanical noise. Verify the `speexdsp-ns` dep is in the satellite image
   or skip this knob.

Env plumbing follows the existing pattern (`RADIOBOX_WAKE_PATIENCE`,
`RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD`, `RADIOBOX_WAKE_SPEEX_NS` →
`wakeword.env.j2` → group_vars; default = current behaviour so dev VMs and
fixtures are unaffected unless set).

## Test surface

- Unit: fixture-driven `run_loop` tests (existing `_OneShotWakeModel` pattern
  in `satellite/tests/test_wakeword_dispatch.py`) extended with a model stub
  that scores high for 1 frame vs 3 frames — patience must reject the former,
  fire on the latter. VAD/speex knobs: assert `Model(...)` constructor args
  from config (patch `wakeword.Model`).
- e2e: `deploy/satellite/tests/wakeword-fixture-e2e.sh` must still pass with
  patience enabled (fixture WAV holds the phrase long enough).
- Live: watch false-wake rate in the span archive for a week after enabling
  each knob (one at a time), and — once 02 lands — replay the clip corpus.

## Success criteria

False wakes < 2/day with < 3 % loss of true wakes (measured by the 20 s
follow-up heuristic over the span archive), wake latency increase ≤ 250 ms.

## Comments
