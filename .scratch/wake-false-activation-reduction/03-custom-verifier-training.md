# Train a custom verifier (second-stage model) on the household corpus

Status: ready-for-human (re-labelled 2026-09-21: needs the NAS corpus mounted, a training run and a human ship decision — run as a supervised session, not from the loop; was ready-for-agent, re-triaged 2026-09-13) — UNBLOCKED: the re-collected corpus (325 labelled clips at 2 s preroll, 2026-08-30 labels on the NAS) reproduces 100 % under `wake_replay.reproduction_report`, which was the blocker. Train on the settled labels and EXCLUDE the 9 clips in `human-queue/QUEUE.md` until mazda calls them (clip 6, the quoted-phrase case, sets policy). Shadow-mode rollout per the plan below; ship decision is human.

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
