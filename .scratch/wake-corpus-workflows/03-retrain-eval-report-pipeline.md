# Retrain-eval-report pipeline: the recurring corpus-ops loop

Status: needs-info — blocked on the verifier shipping (parent 03) and this
series' 01 (adjudication is a reused stage here). Design recorded now so the
monthly loop isn't reinvented later.

## What recurs

Parent 03's retraining loop, made operational. The corpus grows ~15–25
clips/day and the false-wake mix shifts (seasons, appliances); the deployed
verifier's separation will drift. Monthly-ish, locally (NAS is LAN-only —
this can never be a cloud scheduled routine; run manually or via /loop):

1. **Sync** (script): pull new clips + spans since last run's high-water
   mark; feature-extract (whisper local); span-join label.
2. **Adjudicate** (workflow 01, reused via `workflow({scriptPath})` or
   rerun): only NEW disagreements — expect a handful per month.
3. **Retrain** (script): `train_custom_verifier` on the grown corpus,
   fresh held-out split, emit `verifier-hey_jarvis-<date>.pkl`.
4. **Compare** (script): replay harness ROC — candidate .pkl vs deployed
   .pkl on the held-out split; plus live shadow separation from span
   telemetry (`attrs.verifier_score`) since the last run.
5. **Memo** (agent): synthesise 3+4 into a one-page recommendation —
   deploy candidate / keep deployed / ALERT separation degrading. A single
   critic agent pressure-tests the memo (repo already has the critic agent
   type); no judge panel.
6. **Deploy on approval** (human): copy .pkl to the Pi host volume (no
   image rebuild — parent 03's delivery decision), bump
   `RADIOBOX_WAKE_VERIFIER_PATH`.

Agent stages are only 2 and 5 — everything else is deterministic scripts.
That's the right ratio: the workflow harness earns its place for judgment
(adjudication, memo+critic), not for compute.

## Drift alarm (why step 4's live half matters)

The offline ROC only sees clips that fired at ≥0.72 under the CURRENT
detector config. Once the verifier gates fires, rejected wakes still upload
clips (the clip saves at detection, before verifier rejection — verify this
ordering when parent 03's satellite integration lands; if not, make it so,
or the corpus goes blind to exactly the clips the verifier rejects and
retraining data collapses to survivors only).

## Trigger & cadence

Manual first two cycles (the memo needs human trust-building). After that a
local `/loop`-style monthly reminder is enough — the run needs the laptop on
the LAN anyway. Not worth cron infrastructure.

## Success criteria

Each cycle ends with: labels.csv current, a dated .pkl + held-out report, a
memo with an explicit recommendation, and (if deployed) the span telemetry
confirming the new threshold within a week. Drift alarm has never silently
skipped a month (the /loop reminder, not memory, owns the cadence).
