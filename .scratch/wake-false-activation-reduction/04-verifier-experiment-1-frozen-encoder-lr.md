# Verifier experiment 1: frozen detector encoder → fire-instant window → logistic regression

Status: done (2026-10-01, run on the Mac Studio in jj workspace `radiobox-verifier-exp1`; code + issue updates on branch `wake-verifier-exp1`, not yet on main). Result: GO by the pre-registered bar (97.4 % false rejected at 1.2 % true loss, deployable threshold); verdict + re-fire tables in [03](03-custom-verifier-training.md) comments; report + weights on the NAS at `wake-training-set/verifier-2026-10-01/`. The go call stays human.

Parent: [03 custom verifier training](03-custom-verifier-training.md). This file
is the day-one experiment 03 has been waiting for, now that the replay-usable
corpus is 887 labelled clips (519 true / 368 false, 2026-08-10 → 10-01,
`wake-training-set/` on the NAS, no human queue open). It does not ship
anything — it answers "does the detector's own embedding, at the instant it
fired, separate this household's real wakes from its false ones?" and leaves a
dated report + candidate weights behind.

## Question and pre-registered bar

H1: a linear classifier on the OpenWakeWord embedding window at the fire
instant rejects ≥ 80 % of false wakes at ≤ 2 % true-wake loss on **days it has
never seen** (03's success criterion). Baseline to beat: `wake_confidence`
alone, AUC 0.639 historically — the dial that cannot fix this.

Read the verdict off the day-grouped CV table, not the best fold:

| verdict | held-out false rejected @ ≤ 2 % true loss | then |
|---|---|---|
| go | ≥ 80 % overall, min fold ≥ 60 %, post-09-20 split agrees | 03 step 2–4: numpy scorer in the satellite, shadow week, threshold from shadow data |
| partial | 50–80 % | still worth shadow mode (prod is ~2–3 false/day post-VAD; 60 % rejection reaches the < 1/day goal) — but run experiment 2 before the ship decision |
| no-go | < 50 %, or AUC < 0.8 | the oww embedding does not carry the room/voice signal; experiment 2 (frozen Whisper encoder, same window, same recipe) is the next day |

## What the "real detector window" is (verified 2026-10-01 against the installed oww 0.6.0)

- `hey_jarvis` takes **16 embedding frames × 96 dims** (`Model.model_inputs['hey_jarvis'] == 16`,
  `preprocessor.get_features(16).shape == (1, 16, 96)`). Each embedding covers 76 mel
  frames (760 ms) and they step 80 ms, so the window spans **~1.96 s of audio ending at
  the fire frame** — which is exactly why the clip preroll is 2000 ms, and why clips replay
  at 100 % with the peak at a median 2000 ms in (README, 2026-08-30).
- At inference oww's own verifier hook feeds **this very tensor** to
  `verifier.predict_proba(get_features(16))` whenever the raw score ≥ 0.1 (`model.py`
  ~L320). Training on the same tensor at the replayed fire frame is therefore
  train/inference-aligned by construction — the misalignment 03 §2 warned about is gone
  once the window is anchored on the fire, not on "whatever frames scored ≥ 0.5".
- The anchor is `wake_replay.fires(scores, confidence=0.72, patience=0)` on frame
  scores from a detector built like prod: `Model(wakeword_models=['hey_jarvis'],
  vad_threshold=0.5)` (`group_vars/all.yml`: confidence 0.72, detector VAD 0.5 since
  2026-09-20, patience 0). With `vad_threshold` set, oww zeroes gated frames inside
  `predict`, so `fires` applies the production VAD gate for free.

Consequence worth stating up front: **clips that do not re-fire under today's config
are out of the verifier's domain.** The verifier only ever sees fires, so clips VAD 0.5
now blocks (expected ~2 % of true, ~59 % of the pre-09-20 false wakes, per 01's sweep)
are excluded from train AND eval, and reported as a separate line. Training on them
would teach the verifier to reject things prod already rejects, and inflate the score.

## Environment facts (so the day does not start with yak-shaving)

- Train in **`satellite/.venv`** (python 3.13, openwakeword 0.6.0, onnxruntime 1.25.1,
  scikit-learn 1.8.0, numpy 1.26.4): same oww version as the Pi image, and it already has
  sklearn. `tools/turn_audit/.venv` has no oww (and numpy 2.4 vs the satellite's `<2` pin) —
  run the turn_audit modules under the satellite venv with `PYTHONPATH=tools/turn_audit/src`.
- On macOS oww must be built with `inference_framework='onnx'` (no tflite-runtime wheel);
  `openwakeword.utils.download_models(['hey_jarvis_v0.1'])` fetches both model files
  (done 2026-10-01 in `satellite/.venv`). **Prod runs tflite** (Linux wheel; Containerfile
  builds `Model(wakeword_models=['hey_jarvis'])` bare). Same graph, different runtime —
  float-level embedding differences expected, not structural. Not a day-one concern;
  a pre-ship parity check is listed below.
- **The Pi image has no scikit-learn** (`satellite/pyproject.toml`). So the shipped
  artefact is NOT oww's `.pkl`: export the fitted scaler + LR as plain arrays
  (`mean, scale, coef, intercept` in one `.npz`/JSON) and score with numpy
  (`sigmoid(coef · ((x − mean)/scale) + intercept)`). ~10 lines on the Pi, no pickle
  version coupling, no 30 MB of sklearn/scipy in the image.
- Data: `adukiman@aduki-nas.local:/volume1/docker/radiobox-logs/wake-training-set/`
  (91 MB; `clips/date=*/…wav`, `labels-2026-08-30/labels.csv` 325 rows,
  `labels-2026-10-01/labels.csv` 562 rows, each with `features.jsonl` transcripts for
  error analysis). Pull with `nas_transport.pull_dir` semantics (tar-over-ssh, `scp` is
  broken on the NAS) into `~/radiobox-wake-corpus/training-set/`.
- WAVs: 16 kHz mono int16, 2.4–6.0 s (2000 ms preroll + first capture window).

## Corpus shape that drives the split design

Per ISO week, true/false: W33 52/50 · W34 29/72 · W35 56/66 · W36 62/63 · W37 105/47 ·
W38 53/44 · **W39 107/20 · W40 55/6**. The step at W39 is the 2026-09-20 VAD-0.5 deploy —
the corpus straddles a detector-config change. False wakes are 94 % daytime
(08:00–20:00, peak 17:00–19:00 = TV/radio bleed and room speech), the overnight
mechanical cluster is gone. Confidence barely separates: true median 0.944, false
median 0.882, both floors ~0.72.

Hence two evaluations, both with whole days as the unit (same-day clips share the
programme on the TV, the speaker, the appliance, the retry burst — random clip
splits would leak):

1. **Day-grouped 5-fold CV over the 53 days** (`GroupKFold`, group = UTC date, folds
   balanced on false count). Headline numbers come from here: pooled out-of-fold scores
   → ROC AUC, and false-rejection at 1 / 2 / 5 % true loss; per-fold min/max.
2. **Temporal split: train ≤ 09-19, test 09-20 → 10-01.** The test set IS the
   deployment regime (post-VAD fires only; ~160 true / ~26 surviving false). Only ~26
   negatives, so this is a sanity check with wide error bars, not the headline — but if
   it disagrees with (1) the verdict is "partial" at best.

Label hygiene: train on all 887 (608 heuristic-agree, 264 agent, 15 human), then
repeat training on heuristic-agree rows only and test on everything — if the agent
rows are noisy the second model will not be worse on them. Quoted-phrase clips stay
positive (policy 2026-08-30); the name without the phrase stays negative (policy
2026-10-01).

## The day

~7 h at the keyboard; the compute is minutes (887 clips × ~3 s ≈ 45 min of audio;
oww streams far faster than real time).

1. **Pull + env (30 min).** `wake-training-set/` → `~/radiobox-wake-corpus/training-set/`;
   confirm 907 wavs, join the two `labels.csv` → 887 rows, every `clip_id` resolves to a
   file. Confirm the ONNX model loads in `satellite/.venv`.
2. **Feature extraction script (90 min, TDD).** `tools/turn_audit/src/wake_verifier.py`,
   pure like `wake_replay.py`: given per-frame `(score, window)` pairs from an injected
   function, pick the anchor frame (`fires(..., confidence=0.72)`), return the (16, 96)
   window, the score, the offset, and `None` when the clip does not re-fire. A thin
   runner wraps the real `Model(..., vad_threshold=0.5, inference_framework='onnx')`,
   streaming 1280-sample frames exactly as `wake_replay.score_frames` does and calling
   `model.preprocessor.get_features(16)` right after the firing `predict`. `model.reset()`
   between clips (fresh 4 s of random-noise priming buffer — same as production's
   `_per_turn_cleanup`). Cache everything to one `features.npz` (887 × 16 × 96 float32
   ≈ 5 MB + labels, dates, scores) so modelling iterations take seconds. Unit tests
   with a fake feature fn: anchors on the first gated fire, excludes non-firing clips,
   never reads audio.
   Optional, train-only: oww's own augmentation of N random 0–1280-sample start offsets
   per positive clip — cheap jitter, record whether it helps.
3. **Run extraction (15 min).** First output is the **re-fire table** by label and by
   regime (pre/post 09-20): this is `reproduction_report` at today's config, the gate 03
   demands before any training. Expect ≈ 98 % of true clips and ≈ 40 % of pre-09-20 false
   clips to re-fire, nearly all post-09-20 clips (they fired under this config live). A
   true re-fire rate well below 95 % means the corpus or the replay is wrong — stop and
   look before modelling.
4. **Models (2 h).** All logistic regression, `class_weight='balanced'`, `StandardScaler`
   first, C swept over {1e-3 (oww's default — tuned for dozens of clips, likely far too
   strong here), 1e-2, 1e-1, 1}:
   - **A — flat 1536-d** (the window as oww's hook delivers it; the shippable shape).
   - **B — mean-pooled 96-d** (03's "pooled vector"), and B′ mean‖std 192-d. Pooling is
     a fixed linear map of the window, so a pooled LR can be re-expressed as a flat
     1536-d LR with tied weights and shipped through the same numpy scorer — no extra
     runtime path.
   - **Baseline — `wake_confidence` alone** (one feature). Must reproduce ≈ 0.64 AUC.
   Report per variant: AUC, false rejected at 1 / 2 / 5 % true loss, fold min/max, and the
   temporal split. Pick by the 2 %-loss column on the day-grouped CV; prefer A unless B is
   within noise (fewer parameters, less drift).
5. **Error analysis (90 min).** Join out-of-fold scores to `features.jsonl`: list the
   false wakes the winning model would still pass (sorted by score) and the true wakes it
   would reject, with transcript, hour, confidence, label_source. Name the families —
   expect the near-miss negatives ("Hey Dylan", "Hey Jonathan") to be the hard false
   wakes and faint/far-field or shouted-from-another-room wakes to be the rejected trues.
   Check the rejected trues against `label_source`: if they cluster in `agent` rows the
   labels, not the model, are suspect → re-adjudicate those few before believing the
   loss figure.
6. **Write-up (60 min).** `~/radiobox-wake-corpus/verifier/2026-10-01/report.md` +
   `verifier-hey_jarvis-2026-10-01.npz` (winning scaler+LR arrays, fitted on ALL 887
   re-firing clips, with the CV table it was chosen on); push both to the NAS as
   `wake-training-set/verifier-2026-10-01/`; append the verdict table + re-fire table to
   03's comments and set 03's status for the next step (see "then" column above).

## Not on day one, written down so it is not re-derived

- **Shadow-mode plumbing (03 step 2–3)** goes in `detect_loop` right after
  `best_score >= cfg.confidence` and BEFORE/independent of `wake_turn.handle_wake_turn`:
  `model.preprocessor.get_features(16)` → numpy scorer → `verifier_score`, emitted as
  `attrs.verifier_score` on the `wake.capture` span next to `wake_confidence`;
  `RADIOBOX_WAKE_VERIFIER_PATH` (empty = off), `_THRESHOLD`, `_MODE=shadow|enforce`.
  Deliberately NOT via oww's `custom_verifier_models` kwarg: that hook *replaces* the
  score in `predict` (no shadow mode, threshold tangled with `wake_confidence`, needs
  sklearn on the Pi). Clip spooling already happens at detection, so rejected fires
  still reach the corpus (the drift-alarm requirement in `wake-corpus-workflows/03`).
- **Delivery**: `.npz` via a host volume (`/var/lib/radiobox/models`, new `Volume=` on
  `radiobox-wakeword.container.j2` → that is a quadlet structural change, so one
  `make test-from-scratch-deployment` is owed when it lands), not an image bake, so the
  monthly retrain (`wake-corpus-workflows/03`) is a file copy + env bump.
- **tflite ↔ onnx parity check before enforce**: run the extraction for ~20 clips inside
  the satellite image on the Fusion VM (tflite, the Pi's wheel) and compare windows with
  the laptop's ONNX ones; if the verifier score moves by more than the shadow data's
  noise, extract training features with tflite in the VM instead. Cheap, do it in the
  shadow week.
- **Experiment 2 (only if 1 is partial/no-go)**: frozen Whisper encoder (the
  `whisper-large-v3-mlx` we already run for transcripts) over the same 2 s window →
  mean-pooled → LR, identical split/metrics so the two tables are comparable. It cannot
  run on the Pi; it would have to run on the Mac Studio behind the boop, so it only earns
  its place if it clearly beats experiment 1.

## Risks

- **Few post-VAD negatives** (~26 in the temporal test; ~150 surviving false wakes
  overall after the re-fire filter). The CV number is honest but the CI is wide; the
  shadow week, not this day, picks the threshold.
- **Regime shift inside the training set**: pre-09-20 clips were collected without the
  VAD gate; the re-fire filter restores the gate offline, but the room/mic/season still
  drift. The temporal split is there to catch it.
- **Label noise** in the 264 agent rows — the heuristic-agree-only retrain is the check.
- **Over-reading one day**: a verifier that rejects 80 % offline can still lose real
  wakes the family notices. Shadow mode exists for that; do not skip it on a good table.
