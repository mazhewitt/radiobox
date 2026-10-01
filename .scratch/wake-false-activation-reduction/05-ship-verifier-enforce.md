# Ship the wake verifier on the Pi — enforce from day one

Status: ready-for-agent (decided 2026-10-01 by Maz: **no shadow week — enforce directly**, watch it live, adjust the threshold if real wakes go missing. Implementation is agent work in a jj workspace off main; the Pi deploy is run by Maz from a clean workspace — `! cd ~/radiobox-hotfix && caffeinate -i make update-pi` — per `prod-deploy-denied-in-auto-mode`.)

Parent: [03](03-custom-verifier-training.md) steps 2–4, collapsed. Weights and evidence:
[04](04-verifier-experiment-1-frozen-encoder-lr.md) → NAS `wake-training-set/verifier-2026-10-01/`
(97.4 % of held-out-day false wakes rejected at 1.2 % true loss; the 5 flagged losses were
human-checked and are real wakes, two of them "hey jarvis" in a silly voice — accepted).

## What ships

A numpy second-stage scorer in the satellite's detect loop. At the instant the detector
fires, score the window it fired on; below the threshold, **do not start the turn** — no
boop, no capture, no dispatch — but still save the clip and emit a span so the loss is
measurable. Everything else about a wake turn is untouched.

### 1. Scorer — `satellite/src/wake_verifier.py` (new, pure, ~40 lines)

- `load(path) -> Verifier | None`: `np.load(path)` → `mean, scale, coef` (1536,), `intercept`,
  `input_shape == [16, 96]`; returns `None` (logged once) if the path is empty/missing/unreadable.
  Never raise into the loop: a broken file means "verifier off", not "wake dead".
- `score(window: np.ndarray) -> float`: `window` is `(16, 96)` or `(1, 16, 96)`;
  `p = 1/(1+exp(-(coef @ ((window.reshape(-1) - mean) / scale) + intercept)))`.
  This is the `scorer` string stored inside the `.npz`; assert against it in a test using the
  real file (`train_eval.py` already proved it equals sklearn's `decision_function` to 1e-6).
- `window_of(model) -> np.ndarray | None`: `model.preprocessor.get_features(16)[0]`; `None`
  when the model has no `preprocessor` (every `FakeModel`/`_OneShotWakeModel` in the satellite
  tests) → verifier skipped for that fire. Keeps the existing test-suite green without touching
  40 monkeypatches.

### 2. Hook — `satellite/src/detect_loop.py`

Right after the confidence/patience gate passes and `wake_detect_ns` is stamped, before
`wake_turn.handle_wake_turn`:

```
verifier_score = None
if verifier is not None:
    w = wake_verifier.window_of(model)
    if w is not None:
        verifier_score = wake_verifier.score(w)
if verifier_score is not None and cfg.wake_verifier_mode == "enforce" and verifier_score < cfg.wake_verifier_threshold:
    _reject_wake(...)      # see below
    _per_turn_cleanup(model); _aec_frame_counter = 0; _wake_patience_streak = 0
    continue
wake_turn.handle_wake_turn(..., verifier_score=verifier_score)
```

- `window_of` MUST be read before anything else touches the model — `_per_turn_cleanup`
  resets the embedding buffer.
- `_reject_wake`: new `turn_id`, one span `wake.verifier_rejected`
  `{wake_confidence, verifier_score, verifier_threshold}`, and
  `clip_spool.save_async(preroll=preroll.slice_from(wake_detect_ns − wake_clip_preroll_ms), captured=[], turn_id, confidence=best_score)`.
  The rejected clip has only the 2 s preroll — that is the whole verifier window, so it
  replays and relabels fine. The labelling pipeline sees no dispatch → heuristic `false`;
  if Whisper hears the phrase it becomes a disagreement → adjudication. **That is how a lost
  real wake surfaces**, so neither the span nor the clip is optional.
- Then reset and continue (same cleanup as a completed turn) so the tail of the phrase
  does not re-fire into a second rejection.
- `handle_wake_turn` gains `verifier_score: float | None = None` and puts
  `attrs.verifier_score` (rounded 4 dp, omitted when None) on the existing `wake.capture`
  span beside `wake_confidence` — the accepted-fire record, for the threshold analysis later.

### 3. Config — `satellite/src/config.py`, env, Ansible

| env | Config field | default | Pi |
|---|---|---|---|
| `RADIOBOX_WAKE_VERIFIER_PATH` | `wake_verifier_path: str` | `""` (off) | `/var/lib/radiobox/models/verifier-hey_jarvis.npz` |
| `RADIOBOX_WAKE_VERIFIER_THRESHOLD` | `wake_verifier_threshold: float` | `0.62` | `0.62` |
| `RADIOBOX_WAKE_VERIFIER_MODE` | `wake_verifier_mode: enforce\|shadow` | `enforce` | `enforce` |

- Threshold **0.62 = the 1 %-true-loss point** on the experiment's out-of-fold probabilities
  (0.70 = 2 %, 0.87 = 5 %; `results.json` → `oof_prob_thresholds_indicative`). At 0.62 the
  measured false-wake rejection is still 97.4 % (B C=0.1, `rej@1%`), so the cheaper-for-the-
  family side costs nothing. Adjust by env, no code.
- `shadow` is kept as a three-line mode (score + attrs, never reject): it is the rollback-
  with-data path if enforce misbehaves. Not used on day one by decision.
- `wakeword.env.j2` + `group_vars/all.yml` (`wake_verifier_path: ""`, threshold, mode) and
  **Pi-only** `wake_verifier_path` in the Pi host/group vars. The dev VMs run a fixture WAV
  through the detector (`wake_fixture_path`, a voice the verifier never saw); leave the VMs
  OFF or the VM leg of `test-all` starts failing on a rejected fixture wake.
- `openspec/specs/wakeword-packaging/spec.md` lists the env vars — add the three.

### 4. Delivery — the `.npz` and its volume

- Commit the weights to the repo at `deploy/satellite/models/verifier-hey_jarvis-2026-10-01.npz`
  (64 KB; `np.load` with default `allow_pickle=False` — the file holds only float arrays and
  `<U` strings, verify in the load test). Provenance beats a NAS fetch at deploy time.
- Ansible: `file` task for `/var/lib/radiobox/models` (rootful podman will not create it —
  `quadlet-source-of-truth-landmine`) + `copy` to `/var/lib/radiobox/models/verifier-hey_jarvis.npz`
  (dated source, undated destination, so the env var never changes on a retrain);
  `Volume=/var/lib/radiobox/models:/var/lib/radiobox/models:ro` on
  `deploy/ansible/roles/quadlet_install/templates/radiobox-wakeword.container.j2` (edit the
  template, not `deploy/satellite/quadlets`).
- A new `Volume=` is a quadlet structural change → **one `make test-from-scratch-deployment`**
  before the Pi deploy (CLAUDE.md).
- Verify role: `verify-pi` read-only check that the file exists and `wakeword.env` names it
  (mirrors the `wake-clips` dir check at `roles/verification/tasks/main.yml` ~L159).

### 5. Tests (TDD, in this order)

1. `satellite/tests/test_wake_verifier.py`: `score` reproduces the stored `scorer` formula on
   the committed `.npz` for 3 synthetic windows; `load("")`/missing → `None`; `window_of` on a
   model without `preprocessor` → `None`.
2. `test_wakeword_verifier_hook.py` (pattern of `test_wakeword_clips.py`): fake model WITH a
   `preprocessor.get_features(16)` returning a fixed window; verifier object monkeypatched to
   return 0.1 → no boop/dispatch, one `wake.verifier_rejected` span with the three attrs, one
   clip in the spool with `captured=[]`; verifier → 0.9 → normal turn and `wake.capture` carries
   `verifier_score`; mode `shadow` + 0.1 → normal turn, score still on the span; path `""` →
   no verifier attr at all (today's behaviour byte-for-byte).
3. `deploy/_lib/tests` or the Ansible render test, whichever the repo already uses for
   `wakeword.env.j2`: the three new lines render; VM render has `RADIOBOX_WAKE_VERIFIER_PATH=`.
4. Existing satellite suite stays green unmodified (the `window_of → None` path).

## After deploy — what "is it ok" looks like

- Boops for TV/radio speech should all but stop: ~2–3/day → well under 1/day.
- Real wakes the verifier rejects show up three ways: Maz notices; `wake.verifier_rejected`
  spans in Loki (`attrs.verifier_score` just under 0.62 = near misses — the first thing to
  look at); the labelling pipeline turns them into transcript disagreements. Run
  `radiobox-wake-labels extract` after a week — the rejected-clip count vs rejected-with-
  phrase count IS the live loss rate.
- Expected weak spots from the experiment: "Hey Jarvis, stop" over breakfast radio (3.1 % vs
  1.5 % loss), silly voices, mumbled far-field. If stop-over-playback shows up, the lever is a
  lower threshold while playback is active (the orchestrator knows playback state; the
  satellite does not — a later step, not this one).
- Adjustment is `wake_verifier_threshold` in group_vars + `make update-pi`; rollback is
  `wake_verifier_mode: shadow` (keeps the data) or `wake_verifier_path: ""` (off).

## Not in scope

tflite↔onnx parity ceremony (the ONNX replay already matched live tflite `wake_confidence`
to 4 dp on 98 % of fires, so the embedding models agree); the playback-conditioned
threshold; the monthly retrain loop (`wake-corpus-workflows/03`) — it becomes real only once
this has run for a month.
