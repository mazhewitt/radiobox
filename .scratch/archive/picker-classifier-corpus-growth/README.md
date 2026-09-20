# Picker classifier needs more training data

Status: done (closed 2026-09-20 — picker_kind signal shows 5.6 % LLM fallback in prod, corpus is representative)
Reported: 2026-05-14
Reporter: mazda (surfaced during S3.7 router-cleanup-and-classifier-picker)

## 2026-05-14 update — first activations pass

Option (1) activations-driven retrain landed. 62 Pi activation JSONs were pulled (`mazhewitt@radiobox-pi:/var/lib/containers/storage/volumes/radiobox-activations/_data/`), curated into `crates/radiobox-orchestrator/data/activations-corpus/`, and the trainer extended to read them alongside `sounds/manifest.toml`. New eval example `eval_picker_on_activations` measures classifier accuracy against the corpus directly.

Of 62 JSONs, 36 carry both transcript + dispatched command and become training rows; 26 are wake-false-positives or partial captures (no ASR or no command — trainer skips them). **Corpus deltas:**

- shopping-list: 0 → 3 examples (class was effectively dead; now has real anchors)
- bbc: 38 → 50; weather: 8 → 10; timer: 7 → 12; llm_fallthrough: 15 → 27
- Total: 66 → 102 examples; vocab: 99 → 117

**Held-out signal (pre-retrain) on Pi data:** 32/36 (89%) correct, 4 misroutes, of which 3 were sub-threshold (hybrid LLM-fallback would catch) and 1 was confidently wrong (`jarvis play the weather show` → bbc at 0.72 — over threshold).

**Labelling bug surfaced.** Two rows had `intent.command = weather_query` because the production LLM-aggregator mis-handled "play the weather show" / "play the news and weather" — the user wanted to *play a programme*, but the system dispatched `weather_query`. The Pi-recorded label is "what the system did", not "what was correct". The two rows are now corrected by hand (`intent.command` → `play_audio` with a `_relabel_note` field) before training. **This is the broader principle for option (1): activations are biased by the system's existing mistakes. A retrain pipeline without human label review will bake in those mistakes.**

**Post-retrain:** 36/36 on Pi data, but it's all in training now — this is memorisation, not generalisation. The honest measure of the retrain win is the *delta* on the previously-held-out 36 rows, not the post-retrain accuracy.

**Still open:** shopping-list at 3 examples is fragile (only learned "add X to the shopping list" — paraphrase variants like "put X on the list" untested). Option (2) synthetic-augmentation remains useful for that class specifically. The next pull cycle will tell us whether the bbc=50 dominance (49% of corpus) skews routing on novel inputs.

## What

The TF-IDF + LR picker classifier shipped in S3.7 was trained on `sounds/manifest.toml` — 68 corpus utterances built originally for the eval matrix, not for classifier training. The effective per-class distribution is too small for robust generalisation:

| class           | corpus count | reachable-by-picker | comment |
|-----------------|--------------|---------------------|---------|
| weather         | 8            | 8                   | all paraphrases of "what's the weather + horizon" |
| bbc             | 38           | ~16                 | ~22 are live-station phrasings that claim via regex and never reach the picker |
| timer           | 7            | ~0                  | most timer phrasings claim via regex |
| **shopping-list** | **0**      | **0**               | corpus pre-dates the skill — classifier weights are essentially random for this class |
| llm_fallthrough | 15           | 15                  |   |

The classifier hits 100% training accuracy because it has effectively memorised the corpus. The S3.7 matrix evaluated on the same data, so its 97.1% accuracy across all five arms says "we didn't break routing," not "the classifier generalises."

## Impact

**Today, contained — but the failure mode is more interesting than expected.** S3.7's UTM smoke (`openspec/changes/router-cleanup-and-classifier-picker/tasks.md` §5.3) sent "is it gonna chuck it down later" — a novel weather paraphrase with zero overlapping vocab. Result on the deployed VM (2026-05-14):

```
[router] hybrid: classifier confident, using its pick
   picker_pick=llm_fallthrough  confidence=0.9896  mechanism="classifier"
[router] turn routed
   route_path="aggregator_fallthrough"  picker_pick="llm_fallthrough"
   picker_kind="-"  skill="weather"  latency_ms=16876
```

The classifier was **confidently wrong** — it predicted `llm_fallthrough` at 0.99 confidence, not `weather`. Why: every input token ("gonna", "chuck", "down", "later") is out of vocab, so the TF-IDF feature vector is all zeros and logits collapse to intercepts. The `llm_fallthrough` class has the highest intercept (+1.92, learned from the 15 corpus rows that mapped there), so it wins by default with high softmax confidence.

The hybrid threshold (0.7) didn't fire the LLM fallback because the classifier reports **high confidence in the wrong answer**, not low confidence. The router treated `llm_fallthrough` as a normal pick → route_path became `aggregator_fallthrough` → the aggregator's union prompt + tools correctly produced `weather_query`. End user got the right answer; the cost was the slower aggregator path (~17s incl. weather fetch) instead of the picker-routed scoped path (~3-4s).

**Worst case is "no worse than pre-S3.7"** — the aggregator safety net catches what the picker misroutes.

**Two fixes that landed in S3.7:**

1. **OOV detection in `predict_tfidf_lr`.** When every input token is out-of-vocab (zero TF-IDF vector before softmax), the classifier returns `(first_class, 0.0)` so the hybrid path falls back to the LLM picker. Verified on UTM ("qwerasdf zxcvbnm pqrstuv" → `classifier sub-threshold confidence=0.0 → falling back to LLM`). Guards against all-OOV inputs (garbage / accidental punctuation-only utterances).

2. **Trainer excludes `expect_unresolved = true` entries.** Negative test cases in `sounds/manifest.toml` ("Play Station Xyzzy", "Play Six Music album") are nonsense inputs the eval matrix uses to verify failure paths, NOT real intents. Including them in training treated `xyzzy` as a bbc-class indicator, which meant "nonexistent xyzzy gibberish" returned `picker_pick=bbc confidence=0.97` — confidently wrong. Filtering them out shrank the corpus from 68 → 66 entries (vocab 102 → 99) and removed `xyzzy` from the bbc-class signal.

**What OOV-detect does NOT fix: partial-OOV-with-stop-word inputs.** The §5.3 case has two in-vocab tokens ("it", "down") that trained on `llm_fallthrough` examples (common in playback-control phrasings like "stop", "louder", "next"). The TF-IDF vector is non-zero but every non-zero component points at `llm_fallthrough`, so the classifier confidently picks that class. The OOV-detect guard doesn't fire because `in_vocab > 0`. The aggregator-safety-net catches it (correct end behaviour, slower path).

The classifier is doing the right thing in a strict sense: "I have signal, and the signal says I don't recognise this — route to aggregator." The aggregator's union prompt + tools then correctly produces `weather_query`. The cost is a longer wall-clock (aggregator path ~3-5 s vs scoped weather ~3-4 s) plus a missed opportunity to fast-path on weather.

**Two real ways to fix the §5.3 class, in order of cost:**

1. **Bigger / more diverse corpus.** Once "gonna", "chuck", "later" are in vocab with weather-class weight, the signal flips and the classifier picks `weather` directly. The three paths below.
2. **Embedding+KNN backend (design §D4).** Semantic similarity sidesteps the surface-token problem — "later" embeds near "today" / "tomorrow" / temporal tokens; "chuck it down" near "rain" / "weather"-cluster phrases. Cost: ~1 day, 22 MB image bloat, runtime dep on `candle` or `ort`. Trigger: if production fallback rates show §5.3-style misroutes are common.

**Going forward, opportunity.** Every hybrid turn that falls back to LLM is a paid 600 ms we'd like to avoid. The bigger and more diverse the training corpus, the more turns the classifier can confidently handle alone. Three paths to widen the data, in order of cost:

## Plausible work (not yet attempted)

1. **Cheapest — activations-driven retrain.** The orchestrator already records every wake-triggered utterance to the activations buffer (`crates/radiobox-orchestrator/src/activations.rs`), with WAV + ASR transcript + dispatched tool + outcome. After N weeks of production use, the buffer accumulates real-user phrasings with ground-truth labels (the dispatched `tool` field maps to skill via the same table `examples/train_picker.rs` uses). Extend `train_picker.rs` to optionally read activations JSON files alongside `sounds/manifest.toml`; rerun `make train-picker` quarterly or when fallback rate spikes. **Cost:** ~0.5 day for the trainer extension; the data accrues for free. Best for steady-state.

2. **Synthetic augmentation.** Hand-write 20–30 paraphrase variants per class into a separate `sounds/picker_aug.toml` (kept distinct from the WAV-backed `manifest.toml` so the eval matrix isn't contaminated). Trainer reads both. Catches OOV gaps before activations accumulate. Especially load-bearing for `shopping-list` (zero corpus examples today). **Cost:** ~2 hours to write the phrases + trainer plumbing. Best for fast bootstrap.

3. **Embedding+KNN backend (design §D4 cascade).** Replace TF-IDF with `all-MiniLM-L6-v2` ONNX embeddings (~22 MB) + cosine-similarity KNN against labelled corpus rows. Embeddings generalise to OOV words by semantic similarity — "boiling" and "hot" are close in embedding space even without overlap. No retrain cost on adding examples (just append). Adds a runtime dep (`candle` or `ort`) and 22 MB to the orchestrator image. **Cost:** ~1 day. Trigger: if hybrid's LLM-fallback rate is high in production (e.g. >40% of picker-routed turns) and the cheap mitigations above don't close the gap.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/classifier.rs` — inference (already supports `embed_knn` in the file format; just the inference path is stubbed).
- `crates/radiobox-orchestrator/examples/train_picker.rs` — trainer, currently reads only `sounds/manifest.toml`.
- `crates/radiobox-orchestrator/data/picker_weights.json` — committed weights, rebuilt by `make train-picker`.
- `crates/radiobox-orchestrator/src/activations.rs` — the existing activations buffer that becomes the training data source for option (1).
- `openspec/changes/router-cleanup-and-classifier-picker/eval-matrix.md` — S3.7 matrix outcome; latency win is on in-distribution rows only.

## When to revisit

Look at the production `picker_kind` distribution after one month of UTM/Pi usage:

- If most picker-routed turns are `classifier` (high-confidence) → no action needed; the corpus turned out to be representative enough.
- If a meaningful chunk are `classifier_fallback_llm` (sub-threshold) → start with option (2) augmentation; ship a corpus refresh.
- If sustained high fallback rate even after (2) → escalate to option (3) embedding+KNN.

The `picker_kind` field on the activations row is what makes this measurable. No action needed before that signal exists.

## Comments

**2026-09-13 (Claude, triage sweep):** `picker_kind` distribution on the Pi, last 30 days: **152 `classifier`** vs
**9 `classifier_fallback_llm`** (5.6 % sub-threshold) among picker-routed turns;
a further 228 turns bypassed the picker entirely (`picker_kind="-"`: regex
claims, follow-ups, `llm_fallthrough`). Per this issue's own rule ("if most are
`classifier` → no action needed") the corpus is representative enough.
Recommendation: close; new-tool corpus rows are covered case-by-case (see the
`seek-relative-corpus` issue and the voice-help lesson that aggregator-only
tools need picker rows).

- 2026-09-20 (Maz, via Claude): **closed as `done`** per the 2026-09-13 recommendation; picker_kind signal shows 5.6 % LLM fallback in prod, corpus is representative. Archived to `.scratch/archive/picker-classifier-corpus-growth/`.
