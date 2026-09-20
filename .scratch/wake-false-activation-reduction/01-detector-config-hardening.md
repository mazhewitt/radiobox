# Detector config hardening: patience, pre-trigger VAD, noise suppression

Status: ready-for-human (decided 2026-09-20: ship VAD 0.5 as phase 1; deploying to the Pi; one live confirmation week owed, then close)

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
   `.scratch/archive/openwakeword-late-fire-tuning/` (late fires already lose command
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

**2026-07-21 (scratch-loop iteration 7):** Plumbing implemented — three
env-gated knobs, ALL defaulting to current behaviour (off): 
`RADIOBOX_WAKE_PATIENCE` (int, 0=off), `RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD`
(float, 0=off — matches openwakeword's own off-sentinel), 
`RADIOBOX_WAKE_SPEEX_NS` (bool). Plumbed through Config/load_config →
wakeword.env.j2 → group_vars/all.yml (off everywhere; no host_vars set).
`speexdsp-ns>=0.1.2,<0.2; sys_platform=='linux'` added to satellite
pyproject (cp311 manylinux wheels exist for aarch64+x86_64; macOS dev venv
unaffected via the marker). Implementer: Sonnet subagent, 2 rounds.

⚠ MAJOR FINDING (critic-proven, upstream-filable): openwakeword 0.6.0's own
`predict(patience=..., threshold=...)` mechanism is BROKEN — it evaluates
patience against `prediction_buffer`, the history of already-patience-
-adjusted scores, so the first high frame zeroes itself, the zero enters the
history, and no frame ever returns non-zero (verified empirically against
the real installed Model.predict: 20-frame sustained 0.9 run → all zeros;
model.reset() restarts the poisoning). Passing the library kwargs would have
SILENTLY DISABLED wake detection. Patience is therefore implemented in
run_loop itself: a `_wake_patience_streak` counter of consecutive raw
scores >= cfg.confidence, reset on any below-gate frame and at all
model.reset()/turn-cleanup points; `model.predict(frame)` is never called
with patience/threshold kwargs (a test asserts this). Consider filing the
defect upstream against openwakeword 0.6.0.

Also hardened per critic: Model construction wrapped so an ImportError with
the speex kwarg (knob enabled before the image rebuild carries speexdsp-ns)
WARNs and retries without speex instead of crash-looping; negative env
values WARN and clamp to off instead of being silently inert.

Tests: 13 new/reworked in test_wakeword_dispatch.py (scripted-score stub
recording predict kwargs; streak-reset boundary cases; speex-ImportError
fallback; config parsing). Satellite suite 223 passed; make test-local
green. NOTE (pre-existing gap, worth its own look): satellite/tests pytest
is NOT wired into make test-local at all — it was run manually; the fixture
e2e (wakeword-fixture-e2e.sh) is VM-only via test-all.

Still open (the issue's actual goal): live tuning — enable ONE knob at a
time on the Pi (suggested order: detector VAD for the 02:00-06:00
vad_speech_ms=0 cluster, then patience 2-3, then speex), watch false-wake
rate + true-wake loss + latency in the span archive for a week per knob,
against the success criteria (<2/day false, <3% true loss, <=250ms added
latency). Corpus replay once 02's clip corpus exists.

**2026-08-09 (sequencing revision):** 02's corpus now exists (486 clips), so
invert the order: build 02's replay harness FIRST and sweep the knob
combinations OFFLINE against the labelled clips (patience 2/3 × detector-VAD
0.3/0.5 × speex, plus combos) instead of burning a live week per knob. Pick
the best combo from the offline ROC, ship that single config, and use one
live week only to CONFIRM it. Same success criteria. Note the offline replay
measures rejection of already-fired clips only — added wake latency
(patience) and any new misses (detector VAD dropping soft real wakes) still
need the live confirmation week + the fixture e2e.


## Offline sweep results (2026-08-30)

Swept against the 325-clip labelled corpus (137 true / 188 false, 21 days,
`wake-clips/labels-2026-08-30/` on the NAS). Valid because
`wake_replay.reproduction_report` passes 100 % on this corpus — the earlier
600 ms-preroll corpus could not have supported this sweep. Method: score every
clip once per detector-VAD setting, then sweep confidence x patience
analytically over the cached frame scores (patience is a pure function of the
score sequence). Speex NOT swept — Linux-only, and the sweep ran on macOS.

Best achievable false/day within a true-wake loss budget:

| loss budget | vad | conf | patience | true lost | false/day | vs 9.0 |
|---|---|---|---|---|---|---|
| 1 % | 0.0 | 0.75 | 0 | 0.7 % | 8.4 | -6 % |
| **3 %** | **0.5** | **0.75** | **0** | **2.2 %** | **3.4** | **-62 %** |
| 5 % | 0.5 | 0.85 | 0 | 3.6 % | 2.7 | -70 % |
| 10 % | 0.5 | 0.80 | 2 | 9.5 % | 1.3 | -85 % |
| 20 % | 0.5 | 0.90 | 3 | 19.7 % | 0.3 | -96 % |

**Detector VAD is the whole story; patience is not worth it.** At production
confidence 0.72, `vad_threshold=0.5` alone costs **2.2 % of true wakes and
removes 59 % of false ones (9.0 -> 3.7/day)**, with no added latency. Patience=2
alone buys the same 62 % reduction for 5.1 % true loss, and it adds 160 ms of
wake latency on top (interacts with `.scratch/archive/openwakeword-late-fire-tuning/`).
Raising confidence alone is near-useless, as the 2026-07-11 AUC analysis
predicted: 0.72 -> 0.75 removes 6 % of false wakes.

**01's success criterion is NOT reachable with these knobs.** < 2 false/day
costs ~10 % of true wakes, not < 3 %. Either accept ~3.7/day as phase 1 and let
the second-stage verifier (03) close the rest, or revise the target.

The 3 true wakes `vad=0.5` costs are milder than 2.2 % suggests: one is the
quoted-speech clip ("He's like, hey, Garvin"), and the other two are the same
17:18 interaction retried, i.e. **one** lost interaction across 21 days.

**The overnight cluster is gone, and that changes the problem.** This window
has only **6 night (22:00-07:00) false wakes out of 188** — the ~38-over-26-days
02:00-06:00 mechanical-noise cluster from the June analysis has not recurred.
False wakes are now overwhelmingly **daytime media and room speech** (182/188).
VAD still blocks 58 % of those, which looks odd for a speech detector until you
read the clips: they are *faint, distant* broadcast bleed that scores below the
VAD gate, while a real user speaks close and loud. So VAD is now acting as a
proximity/loudness gate, not a speech/noise gate — a different mechanism than
this issue originally proposed, and worth knowing before tuning it further.

**Recommendation:** ship `RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD=0.5` alone.
Leave `RADIOBOX_WAKE_PATIENCE=0` and confidence at 0.72.

- 2026-09-20 (Maz, via Claude): **decision — ship `RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD=0.5`
  alone** as phase 1; accept ~3.7 false wakes/day for now and let `03` (verifier)
  close the rest. `group_vars/all.yml` `wake_detector_vad_threshold: "0.5"`,
  patience stays 0, confidence 0.72. Deployed via `make update-pi` the same day.
  Close criterion: after one live week, Loki false-wake count (wake fires with
  `outcome=no_speech`/non-command) roughly halves vs the prior week and true
  wakes are not visibly lost.
- 2026-09-20 10:0x (Claude): **deployed.** `make update-pi` PLAY RECAP ok=206 changed=27
  failed=0; Pi `wakeword.env` renders `RADIOBOX_WAKE_DETECTOR_VAD_THRESHOLD=0.5`;
  `radiobox-wakeword` restarted healthy; `/health` all green. Confirmation week
  runs 2026-09-20 → 2026-09-27: compare false wakes/day (wake fires ending
  `outcome=no_speech` or non-command) against the prior week in Loki, and check
  true wakes were not visibly lost (family report + `success` count in the turn audit).
