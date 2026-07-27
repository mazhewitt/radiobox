# Train a custom verifier (second-stage model) on the household corpus

Status: needs-info (re-triaged 2026-07-21) — blocked on 02's labelled corpus (≥50 true + ≥50 false, ~2–3 weeks accumulation); .pkl shipping (image bake vs host volume) and verifier threshold decisions deferred until training data exists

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
