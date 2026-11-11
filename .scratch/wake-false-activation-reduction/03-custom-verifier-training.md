# Train a custom verifier (second-stage model) on the household corpus

Status: ready-for-human (relabelled 2026-10-03 by the scratch loop — the remaining work is carried by [05](05-ship-verifier-enforce.md), deployed to the Pi 2026-10-02 with the live smoke owed; no agent code work left here; close alongside 05) — was: ready-for-agent — via [05](05-ship-verifier-enforce.md) (2026-10-01: Maz listened to the 5 flagged clips — all real wakes — and called **GO, enforce directly, no shadow week**; "I'll see if it is ok, if it's not good we adjust". Experiment 1 ([04](../archive/wake-false-activation-reduction/04-verifier-experiment-1-frozen-encoder-lr.md)): 97.4 % of held-out-day false wakes rejected at 1.2 % true loss; weights on the NAS at `wake-training-set/verifier-2026-10-01/`. Steps 2–4 below are superseded by 05's spec: numpy scorer (not oww's hook), threshold 0.62 = the 1 %-loss point, rejected fires still spool a clip + span so the live loss is measurable.)

Two independent ways that breaks this issue:

1. **Most positives yield no features at all.** `train_custom_verifier`
   harvests features via `get_reference_clip_features(..., threshold=0.5)`
   — only frames whose model score reaches 0.5 contribute. Replayed, just
   **38 % of our true clips ever reach 0.5** (median peak 0.35). The other
   62 % would contribute nothing, and the survivors are a biased subset
   (the fastest-firing, cleanest, closest-to-mic wakes) — i.e. a verifier
   trained to accept only the easy half of the household's real wakes.
2. **Train/inference feature mismatch.** At inference oww scores
   `preprocessor.get_features(model_inputs[mdl])` — the internal buffer at
   the fire instant, a full ~1.4 s window ending at detection, phrase
   complete. Training on our clips computes features from a window
   containing a truncated phrase plus command audio. Different alignment,
   different feature distribution.

**Unblocks when** the `RADIOBOX_WAKE_CLIP_PREROLL_MS=2000` fix (shipped in
`satellite/`, 2026-08-09) is deployed to the Pi and ~2 weeks of clips have
re-accumulated. The labelling pipeline (`radiobox-wake-labels`) re-runs
unchanged on the new corpus. Re-verify with
`wake_replay.reproduction_report` BEFORE training: if the true-wake
re-fire rate at the prod config isn't high, the corpus is still bad.

Prior status (superseded): ready-for-agent — 02's labels
exist: NAS `wake-clips/labels.csv`, **254 true / 201 false** (floor was
50/50). Use `label_source`/`label_confidence` columns for training
hygiene: heuristic-agree rows are the trustworthy core; consider excluding
`agent`+`low` rows (67 of them) from training and keeping them in eval
only. Recommendation recorded: ship the `.pkl` via host volume (not image
bake) so monthly retrains don't need an image rebuild; training runs stay
on the laptop/Studio (clips never leave the LAN — 02's privacy note).
NB when the satellite integration lands: clips must still upload for
verifier-REJECTED fires (save-at-detection ordering), or the corpus goes
blind to exactly what the verifier rejects
(`.scratch/wake-corpus-workflows/03`).

Blocked on: 02's labelled corpus (the verifier trains directly on those
clips — roughly ≥50 true + ≥50 false is the practical floor, ~2–3 weeks
of accumulation at current rates).

## Context

This is the highest-leverage candidate in 02's evaluation ladder, split out
because it's a training + deployment workstream, not just an evaluation run.
OpenWakeWord ships `openwakeword.train_custom_verifier` for exactly our
problem: a small per-environment/per-voice second-stage model that re-scores
the detection audio *after* the main `hey_jarvis` model fires. The main
model asks "does this sound like the phrase?"; the verifier asks "does this
sound like the phrase *as spoken in this kitchen by these voices*?" —
which is where our false wakes (appliance/overnight transients scoring
0.97+) should separate cleanly even though raw confidence doesn't
(AUC 0.639).

## Work

1. **Training script** (repo-checked, re-runnable as the corpus grows):
   pull labelled clips from the NAS share, feed
   `train_custom_verifier(positive_reference_clips=…, negative_reference_clips=…,
   output_path=…, model_name='hey_jarvis')`, emit
   `verifier-hey_jarvis-<date>.pkl` + a held-out-split report (never train
   on the full corpus — keep an eval split so the ROC in 02 stays honest).
2. **Satellite integration**: openwakeword supports loading the verifier at
   `Model(custom_verifier_models={'hey_jarvis': path}, custom_verifier_threshold=…)`.
   Plumb `RADIOBOX_WAKE_VERIFIER_PATH` / `_THRESHOLD` through
   `wakeword.env.j2` (empty = off, dev VMs unaffected); ship the `.pkl` to
   the Pi like other model assets (image bake vs. host volume — decide; a
   host volume avoids an image rebuild per retrain).
3. **Telemetry**: emit the verifier score alongside `wake_confidence` in the
   `wake.capture` span (`attrs.verifier_score`) so the span archive can
   evaluate the verifier threshold the same way we evaluated the gate.
4. **Rollout**: shadow mode first — log the verifier score but don't gate on
   it for a week; pick the threshold from shadow data; then enforce.

## Retraining loop

The corpus keeps growing (and the false-wake mix shifts with seasons/
appliances). Retrain monthly-ish from the labelling script's latest
`labels.csv`; the span telemetry from (3) tells us when the deployed
verifier's separation degrades.

## Success criteria

On the held-out split: ≥80 % of false wakes rejected at ≤2 % true-wake
loss (verifier threshold chosen from shadow data). Live: false wakes
< 1/day sustained over two weeks with no user-reported missed wakes.

## Non-goals (for this issue)

Full custom wake-word model training (synthetic-data pipeline with our
negatives folded in) stays in 02's candidate ladder — only pursue if the
verifier + 01 knobs don't hit the target; it's 10× the effort.

## Comments

### 2026-10-01 — corpus census + two things to act on

**Data on the NAS** (`/volume1/docker/radiobox-logs/wake-clips`, 1,411 clips / 119 MB, 2026-07-11 → 10-01):

| Tranche | Clips | Labelled | Detector-audio usable |
|---|---|---|---|
| pre-preroll-fix, 07-11 → 08-09 | 507 | 486 (274 true / 212 false), `labels.csv` | no (600 ms preroll) |
| post-fix, 08-10 → 08-30 | 342 | 325 (137 true / 188 false), `labels-2026-08-30/` | yes, 100 % replay |
| post-fix, 08-31 → 10-01 | 562 | 0 | yes, once labelled |

~17.6 clips/day over the 32 unlabelled days. At the second corpus's ratio that is
~240 true / ~320 false, taking the replay-usable corpus to ~900 (~375 true /
~510 false) — enough for the frozen-encoder + linear-head verifier with whole
days held out. Labelling the 562 follows the proven pipeline (`extract` →
`enrich --describer gemini` → `merge` → short human queue); the extract run and
its disagreement count are recorded below.

**1. Retention will delete the labelled audio.** `wake-clips/receiver.py`
prunes `date=` dirs older than `RETENTION_DAYS=90` daily (compose sets 90).
Oldest day is 2026-07-11 → pruning starts **2026-10-09**, eats the first corpus
through ~11-07, then the labelled second corpus (08-10 → 08-30) from
**2026-11-08**. The `labels*.csv` files live outside the dated dirs and survive;
the audio they point at will not. **DONE 2026-10-01:** copied to `wake-training-set/` (see below); `wake-clips/`
itself untouched, so the receiver's sweep is now harmless to the training data.

**2. The span archive on the NAS stopped on 2026-09-13.** `spans/date=2026-09-13/spans.ndjson`
was last written 13:29 local (11:29 UTC) and no later day dir exists, while Loki
holds spans through today. Diagnosis: the exporter's one network call,
`curl -sG` against Loki, had **no timeout**; a response that stalled mid-body at
11:29:04 UTC blocked the `while true` loop for good — container "Up", `.export-state`
cursor pinned at `1789298944551930000` (= that instant), `docker logs` still
showing September ticks, `restart: unless-stopped` useless against a hung
process. Fix landed in the repo (`export-spans.sh`: `--connect-timeout 10
--max-time 120`, guard test `scripts/tests/test_export_spans_curl_timeout.sh`);
**DEPLOYED 2026-10-01 14:29 UTC** (Maz: `docker-compose up -d --build loki-span-export`;
first ticks pruned 06-30 → 07-02, i.e. the loop is alive). Archive backfilled from
Loki with the exporter's own selector: 09-13 replaced with the full day (168 → 358
lines), 09-14 → 10-01 added (10-01 merged with the restarted exporter's output).
Now 90 contiguous day dirs 07-03 → 10-01; the only hole is 08-07, which has no
spans in Loki either (quiet day, not a loss). Up to 10 min of 10-01 lines may
appear twice once the exporter's first non-empty tick lands (its cursor was still
Sept 13 at merge time) — harmless to every consumer, all of which key on `turn_id`.

Considered and not needed for the verifier: Kev (`kev-decision-model/01`, text
only — no audio path) and Prosodia (`alperiox/audio-jevlike`: paused research
prototype, no general pretrained model, its own Phase-1 audio arms barely beat a
constant). The recipe stands: frozen encoder we already run (Whisper encoder /
oww embeddings) → pooled vector → logistic regression on our labels.

**Extract run, 2026-10-01** (laptop, whisper-large-v3-mlx, 2 min 48 s for 562
clips; outputs in `~/radiobox-wake-corpus/2026-10-01/labels-2026-10-01/`, NOT yet
on the NAS): `clips=562 agreed=414 (true=359 false=55) disagreements=148`. The
148 split 133 span-true + no wake phrase heard (the "false wake that dispatched"
family — samples read as room/broadcast speech: "Bill said her food was too
dry", "I'm going to show you some of the key program"), 8 no span at all, 4
span-false + phrase heard, 3 no-span + phrase heard; 18 have empty transcripts
(last time Gemini recovered speech from every one of those). Near-miss family is
present again ("Hi, Jabba, stop.").

Projected tally if the disagreements go the way they did in August: ~365 true /
~195 false ≈ **35 % false**, down from 57.8 % in the 08-10 → 08-30 corpus — the
first corpus-level confirmation of the detector-VAD 0.5 change that shipped
2026-08-30 (`wake-knob-sweep-result`). Treat as provisional until merged.

Next: `enrich --describer gemini` over the 148 (~25 min; sends those WAVs to
the Gemini API — the 2026-08-30 approval covered the last run, re-confirm for
this one) → `merge` → human queue → push `labels-2026-10-01/` to the NAS beside
`labels-2026-08-30/`.

**Training-set folder, 2026-10-01:** `/volume1/docker/radiobox-logs/wake-training-set/`
(outside the retention sweep; 92 MB). `clips/` = all 907 post-fix wavs, 53 day dirs
08-10 → 10-01 (copy, source untouched); `labels-2026-08-30/` (final, 325 rows);
`labels-2026-10-01/` (extract output for the 562, enrich/merge pending);
`labels-pre-fix-2026-08-09/` (labels only — the truncated audio was deliberately
left out); `README.md` records provenance, label policy and status. The NAS
share is only readable from the LAN; training runs pull it with the same
tar-over-ssh as `nas_transport.pull_dir`.

**Enrich + merge, 2026-10-01 (Gemini, approved by Maz for this run):** 148/148
described (0 errors). Adjudicated: 23 true (Gemini heard the wake phrase where
whisper garbled it — "Hi JavaStop", "Hey drivers, play video 4", "Hey Garveystop",
"High job is fully mocked"), 119 false (verbatim room/TV speech, no phrase), 6
uncertain → human queue, all called **false** by Maz the same day (#6 "unreliable, Jarvis" was him
commenting on wake reliability — the name without the phrase stays a negative). `labels.csv` FINAL: **562 rows, 382 true / 180 false =
32.0 % false** (414 heuristic-agree / 142 agent / 6 human), vs 57.8 % in the 08-10 → 08-30
corpus. Pushed to `wake-training-set/labels-2026-10-01/`. Queue table + clips: `human-queue/QUEUE-2026-10-01.md`.

Whole replay-usable corpus now: **887 labelled clips, 519 true / 368 false** across
08-10 → 10-01, no queue open. READY FOR VERIFIER TRAINING. Near-miss negatives for the verifier are plentiful
("Hey, Dylan", "Hey Jonathan", "Hey, uh, mama said", "Hey, Michelle").

### 2026-10-01 — verifier experiment 1 result: GO (pending human call)

Ran [04](../archive/wake-false-activation-reduction/04-verifier-experiment-1-frozen-encoder-lr.md) end to end on the Mac Studio (jj
workspace `radiobox-verifier-exp1`, `satellite/.venv` rebuilt from `uv.lock`, onnx). Report,
weights and every number: NAS `wake-training-set/verifier-2026-10-01/` (`report.md`,
`verifier-hey_jarvis-2026-10-01.npz`, `results.json`, `checks.json`, `errors.txt`, `features.npz`,
`oof.npz`). Code: `tools/turn_audit/src/wake_verifier.py` + `verifier-exp1/`.

**Re-fire table** (prod config: conf 0.72, patience 0, detector VAD 0.5; gate ≥ 95 % true):

| label | pre 09-20 | post 09-20 | all |
|---|---|---|---|
| true_wake | 353/353 (100 %) | 166/166 (100 %) | **519/519 (100 %)** |
| false_wake | 162/339 (47.8 %) | 28/29 (96.6 %) | 190/368 (51.6 %) |

The verifier domain is 709 clips (519 true / 190 false, 52 days). 503/519 trues anchor on the
1920 ms frame, i.e. where prod fired. ONNX replay equals live tflite `wake_confidence` at 4 dp on
98 % of fires.

**Verdict table** (winner **B: mean-pooled 96-d LR, C=0.1**, shipped as a tied-weight flat 1536-d LR
in one numpy line; day-grouped 5-fold CV, 38 false per fold):

| | false rejected (held out) | true loss | AUC |
|---|---|---|---|
| deployable (threshold from inner OOF of the training days only) | **97.4 %** (185/190), worst fold 94.7 % | **1.2 %** (6/519) | — |
| pre-registered (pooled OOF @ 2 % true loss) | 98.4 % (187/190), CI 96.0–99.6 %, fold min 95 % | 1.9 % | 0.996 |
| temporal (train ≤ 09-19 → test 09-20 → 10-01, 28 false), deployable | 92.9 % (26/28) | 0.6 % (1/166) | 0.996 |
| baseline `wake_confidence` | 6.3 % | 2 % | 0.675 |

| bar | needed | got |
|---|---|---|
| overall @ ≤ 2 % loss | ≥ 80 % | 97–98 % → **go** |
| min fold | ≥ 60 % | ~95 % |
| post-09-20 split | agrees | consistent (28 negatives only) |
| AUC | ≥ 0.8 | 0.996 |

- **Not better:** A (flat 1536-d) has the same pooled figure but a worst fold of 74–76 %, since it
  overfits days. B′ (mean‖std) is +1 false wake, inside the noise band, and is non-linear.
  Augmentation adds nothing. Training on heuristic-agree rows only gives 97.9 %, so agent-row
  noise is not hurting.
- **Where the signal lives:** the phrase embeddings (single-position AUC 0.996), not room
  ambience (0.66).
- **Caveat:** labels are Whisper and agent-derived, so this measures rejection of
  "pipeline-says-not-jarvis" fires. A clearly spoken "…Jarvis" from the TV or a visitor is
  under-represented as a negative.
- **Still passed (3):** two radio/room-speech agent rows, and "Unreliable Jarvis" (human).
- **Rejected trues (10):** 4 have garbled transcripts that Gemini adjudicated true (16.7 % of
  the 24 no-"jarvis" trues are lost, against 1.2 % otherwise); listen before trusting the loss.
  4 are "Hey Jarvis, stop…" over playback (3.1 % of stop/pause/volume commands against 1.5 %).
  Shadow-week scores should be split by playback-active at fire.


### 2026-10-01 — human listen on the 5 flagged clips: all TRUE, loss figure stands

Maz listened to the four garbled-transcript rejected trues and the "Hey Jonathan" row
(`human-queue/QUEUE-2026-10-01-verifier.md`): **all five are real wakes.** No label value
changed, so the 1.2 % (deployable) / 2 % (pooled) true loss is as measured, not an artefact
of label noise; the four agent rows are now `label_source: human` on the NAS. Two of the
rejects (08-22 "Garvin", 08-27 "Joris") are **"hey jarvis" said in a silly voice** (one by
his daughter) — Maz is happy for the verifier to reject those. That names the rejected-true
families as: silly-voice (2), mumbled/garbled real wakes (2: "drivers", "tissues"), stop-over-
playback (4), ordinary just-under-threshold (2). "Hey Jonathan" (09-14) was a real wake that
Whisper misheard, so the verifier passing it is correct.

Experiment-1 branch `wake-verifier-exp1` passed `make test-local` on the laptop and is landed
on main with this comment. Next: the go call on shipping (steps 2–4, shadow mode first), then a
`05` implementation issue for the numpy scorer + `verifier_score` span attribute + playback-
active flag + `.npz` host volume.
