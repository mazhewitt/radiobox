# Retrain-eval-report pipeline: the recurring corpus-ops loop

Status: done (implemented 2026-11-14; agent stages adjudicate/memo deferred per option A) — was: units 1-2 landed; remaining: unit 3 (sync) — was: unit 1 landed 2026-11-14; remaining: unit 2 (compare), unit 3 (sync) — was: ready-for-agent (refined 2026-11-11, Maz — **option A: build the deterministic stages now (train/export tool, per-speaker compare report, high-water sync); agent stages (adjudicate, memo+critic) wait for one manual cycle**; three serial units, see "## Refined 2026-11-11") — was: needs-info (re-triaged 2026-09-13) — still blocked on the verifier shipping (`wake-false-activation-reduction/03`, now `ready-for-agent`).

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

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz, option A)

- **Build the deterministic stages now:** retrain/export (step 3), compare (step 4) and sync
  (step 1) above, as tools in `tools/turn_audit`.
- **Defer the agent stages:**
  - step 2, adjudication;
  - step 5, memo + critic.

  Build them after one manual retrain cycle, so we automate what turned out to be painful.
- **The compare report has a per-speaker gate.** A candidate that is worse than the deployed
  weights for **any** speaker is flagged, whatever its overall numbers. This is what stops a
  family-voice retrain from trading Maz's voice for the family's.
- **Deploy stays a human step** (step 6), unchanged.

### Facts checked 2026-11-11 (this corrects the body above)

- **Weights are `.npz`, scored by numpy, not `.pkl`.** The Pi loads
  `/var/lib/radiobox/models/verifier-hey_jarvis.npz`
  (`deploy/ansible/inventory/group_vars/pi.yml:56`), at threshold `0.62` in enforce mode
  (`group_vars/all.yml:159-161`). The env var is `RADIOBOX_WAKE_VERIFIER_PATH`
  (`satellite/src/config.py:346`).
- **The drift-alarm worry is answered.** A verifier-rejected wake still saves its preroll clip
  (`satellite/src/detect_loop.py:65-86`, `wake.verifier_rejected` plus `clip_spool`), so the
  corpus sees what the verifier rejects.
- **Training exists only as the 2026-10-01 experiment** in
  `.scratch/wake-false-activation-reduction/verifier-exp1/`:
  - `extract_features.py` builds `features.npz`;
  - `train_eval.py` does day-grouped CV plus a temporal split, and exports
    `verifier-hey_jarvis-2026-10-01.npz` (mean-pooled LR, the "feat_mean" arm);
  - `checks.py` runs sanity checks.

  Its inputs are `~/radiobox-wake-corpus/training-set/wake-training-set` (a copy of NAS
  `wake-training-set/`: 907 clips + labels) and `~/radiobox-wake-corpus/verifier/2026-10-01`.
  Recorded result: 97.4 % of held-out false wakes rejected at 1.2 % true loss.
- **Existing tooling in `tools/turn_audit`:**
  - `radiobox-wake-labels` (`wake_labels*.py`);
  - `wake_replay.py`;
  - `wake_verifier.py` (anchor extraction, refire table);
  - **`radiobox-voice-replay`** (`voice_session_replay.py`, landed 2026-11-11), the per-speaker
    harness, which already takes `--verifier <weights.npz>`.
- New modules must be added to `py-modules` in `tools/turn_audit/pyproject.toml`, or the
  installed tool won't have them. This is the same landmine as memory
  `satellite-py-modules-manifest`.

### Unit 1 — `radiobox-wake-verifier train | export` (promote the experiment)

- Port `extract_features.py` and the winning path of `train_eval.py` into
  `tools/turn_audit/src/` as a CLI, `radiobox-wake-verifier`:
  - `features <corpus-dir> <out>`;
  - `train <features.npz> <out-dir>`, which writes:
    - `verifier-hey_jarvis-<date>.npz`, in the same array layout the satellite's numpy scorer
      reads;
    - `results.json`: CV + temporal metrics, the threshold at 1.2 % loss, false-reject rate;
    - the held-out split ids, so compare can reuse them.

  Keep only the winning feature arm and its C. The A/B arms stay in `.scratch` as history.
- sklearn is a training-only dependency. Put it in an optional extra (e.g. `[train]`) so the
  nightly audit install doesn't grow.
- **Reproduction proof (the acceptance for this unit):** on the 2026-10-01 training set, the
  tool's metrics match the experiment's `results.json` to within rounding, and the exported
  `.npz` scores the held-out clips the same as the deployed weights: max abs difference
  < 1e-6, or explain any difference. Record it in Comments.
- **Contract test:** an `.npz` from the tool loads in the satellite's scorer. Import the scorer
  function, or copy its load path into a test fixture with a comment pointing at
  `detect_loop.py`, and score a fixture window.
- Unit tests on a tiny synthetic feature set: train → export → reload → identical scores.

### Unit 2 — `radiobox-wake-verifier compare` (report with a per-speaker gate)

- Inputs: candidate `.npz`, deployed `.npz`, the held-out split, and optionally a voice-session
  directory for `radiobox-voice-replay`.
- Output: one markdown report plus JSON, containing:
  - an offline table: held-out false-wake rejection and true-wake loss at the 0.62 threshold
    and at the candidate's own 1.2 %-loss threshold, both weights side by side;
  - **per speaker**: true-wake acceptance per speaker label, from the voice-session replay
    where sessions exist, otherwise from the corpus's speaker labels if any.
    `FLAG: worse for <speaker>` when the candidate loses more than 1 point for any speaker;
  - live separation: the distribution of `attrs.verifier_score` on `wake.capture` vs
    `wake.verifier_rejected` spans since a given date, from the span archive or Loki. This
    describes the deployed weights' drift;
  - a one-line verdict: `candidate better / no better / FLAGGED`. No recommendation prose;
    the memo agent comes later.
- Tests: report rendering on synthetic scores, including a case where the candidate is better
  overall but worse for one speaker and must be FLAGGED (mutation: drop the per-speaker
  check → red).

### Unit 3 — `radiobox-wake-verifier sync` (high-water mark)

- Pull new clips and span labels since the last run's high-water mark, a small state file
  next to the local corpus, into the local corpus directory. Reuse `nas_transport` and the
  existing `wake_labels` label join; don't duplicate them.
- Idempotent: a second run with nothing new is a no-op that says so.
- Tests: the high-water logic with a fake transport.

### Out of scope / later

- The adjudication workflow (step 2) and memo + critic (step 5): after the first manual cycle.
- The cadence reminder.
- A real retrain for family voices: that needs `family-voice-recognition-gap/01` section B (the
  recording sessions, Maz's) to happen first.

## Comments

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic) — Unit 1 landed

Unit 1 is done: the new `radiobox-wake-verifier` CLI (`features`, `train`) lives in tools/turn_audit. On the 2026-10-01 training set it reproduces the experiment exactly, and `make test-local` passes (EXIT=0).

What it does:
- `wake_verifier_features.py` ports verifier-exp1/extract_features.py with the same seeding; openwakeword is imported only when it runs.
- `wake_verifier_train.py` keeps only the winning recipe (B_mean96, C=0.1, class_weight=balanced, no aug): day-grouped 5-fold CV, temporal split at 2026-09-20, then a fit on all clips that re-fire, exported as a flat 1536-d `.npz` in the layout the satellite's numpy scorer reads.
- `train` writes `verifier-hey_jarvis-<date>.npz`, `results.json` (CV and temporal metrics, operating point at 1.2% loss) and `heldout.json` (temporal test clip ids and CV folds).
- scikit-learn and numpy sit in a new optional `[train]` extra. Modules are in py-modules; console script registered. `uv lock` only added packages.
- The gate's turn_audit leg in deploy/test-all.sh now runs `uv run --extra train pytest`.

Reproduction proof:
- Every CV metric matches the experiment's results.json exactly (auc 0.99588; false rejects 0.9737 / 0.9842 / 0.9842 at 1/2/5% loss).
- Temporal metrics match exactly (auc 0.99634; 0.9286 / 0.9643 / 0.9643).
- Scoring the 194 held-out clips with the exported `.npz` vs the deployed verifier-hey_jarvis-2026-10-01.npz: max abs difference 1.7e-7 (< 1e-6, float rounding).
- New 1.2%-loss operating point: threshold 0.676 (OOF true loss 1.16%, false rejected 97.9%). The Pi runs 0.62 (the 1% OOF threshold, 0.615); unit 2's compare report should show that gap.
- `features` stage not run on the corpus (optional); reusing `features.npz` covers the train proof.

Tests (tools/turn_audit/tests/test_wake_verifier_train.py): test_train_export_reload_scores_identically_in_satellite_scorer, test_results_and_heldout_written, test_threshold_at_loss_rejects_at_most_the_loss, test_cli_train. Mutation checks: 4 mutations inside the diff, all red (e.g. dropping the x16 on exported scale fails 3 tests). Gate: make test-local exit 0.

Deferred: units 2 and 3.

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic): unit 2 landed

`radiobox-wake-verifier compare` (tools/turn_audit/src/wake_verifier_compare.py, wake_verifier_cli.py) with per-speaker gate. Retry round fixed all five critic items: non-saturating scorer test (random mean/scale, intercept 0.7); candidate threshold read from results.json `operating_point.threshold` (or --results / --candidate-threshold), never re-fit on held-out; voice-session rows keyed candidate/deployed with a `_session_replayer` seam and an end-to-end FLAGGED test; `load_split` fails loudly on missing held-out ids or empty eval set; candidate scored out-of-sample via unit 1's `wvt.fit` refit (new `--eval-after DATE`; needs `[train]` extra). Trade-off: candidate .npz is not in the offline table, only in voice-session replay. Gate: focused suite 15, turn_audit leg 227, `make test-local` exit 0. Eight mutants (drop /scale, drop intercept, refit threshold on held-out, swap roles, drop missing ids, in-sample scoring, remove per-speaker gate, `>` to `>=`) all red. No findings rebutted (critic's key name corrected: `operating_point`). Deferred: unit 3 (sync).

### 2026-11-14 (scratch-loop, opus-implementer + adversarial-critic): unit 3 landed

`radiobox-wake-verifier sync` (tools/turn_audit/src/wake_corpus_sync.py, nas_transport.py, wake_verifier_cli.py). Fixed all three critic findings:

1. Late arrivals: one bounded remote listing per root (`find . -path './date=*' -type f -exec wc -c {} +`, parsed by `parse_remote_listing`); name+size per date dir compared with local; only differing days pulled. Late clips/backfilled spans in old days and truncated local files are re-pulled.
2. Timeouts: `nas_transport.pull_dir(timeout=None)` bounds tar extraction and ssh wait; on expiry kills ssh and raises RuntimeError "timed out". Sync uses PULL_TIMEOUT_S=300, LIST_TIMEOUT_S=60.
3. New reporting from clip filenames before/after pulls; `SyncResult.new_clips`, `new_days` include the boundary day; "nothing new" only when no day differed (zero pulls).

High-water mark in `.sync-state.json` = newest local clip day, atomic write after all pulls succeed, never backwards. `span-labels.json` rebuilt after any pull.

Tests: test_wake_corpus_sync.py::{test_late_clip_for_a_day_before_the_mark_is_pulled, test_new_clip_on_the_boundary_day_is_reported_as_new, test_partial_local_day_is_repulled, test_every_pull_is_bounded_by_a_timeout, test_parse_remote_listing_from_find_wc}, test_nas_transport.py::test_pull_dir_times_out_on_a_stalled_ssh. 6 mutations, all red. Gate: make test-local exit 0 (turn_audit 227 -> 239). Not verified: NAS `find -exec {} +` support (no NAS access allowed). No findings rebutted.
