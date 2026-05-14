## Context

S3.6 (`scoped-dispatch-bbc-timer-shopping`, archived 2026-05-14) shipped four scoped LLM-using skills behind the picker overlay. Three latency cohorts emerged:

| route_path | mean | what runs | who hits it |
|---|---|---|---|
| `claimed` | ~0 ms | regex match in `Skill::claim` | ~80% of corpus |
| `picker_routed` | ~3–5 s (picker 600 ms + scoped 2.5–4.5 s) | LLM picker + scoped LLM | ~17% |
| `aggregator_fallthrough` | ~9 s (union prompt + union tools) | aggregator LLM | ~3% (audio-only + picker-failure) |

The picker LLM call is the only LLM call on the warm path that does *routing* rather than *intent extraction*. Its prompt is fixed (~5 lines: id + description per advertised skill), input is short text, output is one token. That shape is well below what an LLM is required for.

Three follow-ups bundled into this change:

1. The current `Claim` struct (`crates/radiobox-voice/src/skill.rs`) has `diagnostic: Option<String>` and `stored_result: Option<Result<SkillOutcome, SkillFailure>>` — the latter is outcome-typed (full `SkillOutcome`) which forced S3.6's regex-claiming skills to re-run the regex in `dispatch` rather than cache a `ResolvedCommand` upfront. The S3.6 implementation note explicitly flagged this: "we don't cache the resolved command on the `Claim` because `stored_result` is outcome-typed; `dispatch` re-runs the microsecond regex instead."
2. `SkillRouter` and `SkillPickerRouter` are two public types coupled at runtime (`SkillRouter` holds `Option<SkillPickerRouter>`). The picker is conceptually a private subcomponent of routing; promoting it to a peer type adds surface area without capability.
3. Per-path latency table from `openspec/changes/archive/2026-05-14-scoped-dispatch-bbc-timer-shopping/eval-matrix.md`:
   - Arm A (no picker): 2153 ms mean, 8552 ms p95
   - Arm B (picker, weather only): 3345 ms mean, 12123 ms p95
   - Arm C (picker, all four): 2486 ms mean, 10217 ms p95
   - The +333 ms mean for Arm C vs Arm A is essentially the picker tax × non-claim turn count divided across the corpus. A faster picker shrinks this delta.

Constraints from existing memory and design:

- Same Ollama instance, one `gemma4:e4b` warm chat surface ([[feedback_piggyback_warm_gemma]]). No second resident LLM.
- Eval-matrix gated like S3, S3.5, S3.6.
- No deployed consumers pre-production ([[feedback_no_backward_compat]]).
- Pi mirrors UTM, single container shape ([[feedback_pi_mirrors_utm]]).

## Goals / Non-Goals

**Goals:**

- Eliminate the double-regex pattern by widening `Claim` with `stored_resolved: Option<ResolvedCommand>`. Migrated skills' `claim` stashes the resolved command; `dispatch` reads it back in one step.
- Collapse `SkillPickerRouter` into `SkillRouter`. One public type, one `route()` method, picker as a private field.
- Replace the LLM-call picker with a learned classifier (target <50 ms inference) — the picker's mechanism, not its contract. Add a low-confidence fallback to the existing LLM picker so the worst-case path doesn't get worse.
- Matrix-gate (3) with a strict decision rule (mirror S3.6's) plus a latency floor: ship classifier only if it matches LLM picker accuracy *and* lands under <50 ms p95 inference. Hybrid arm is the safety net.
- Update `skill-routing` spec to generalise the picker mechanism: "a classifier" rather than "an LLM call." Picker-scope and aggregator-safety-net invariants stay verbatim.

**Non-Goals:**

- Touching scoped dispatch or aggregator paths. They keep using `gemma4:e4b`.
- New routing semantics. `route_path` enum stays `claimed | picker_routed | aggregator_fallthrough`. The `picker_routed` path can be classifier-driven or LLM-driven; the wire identifier and downstream behaviour are identical.
- Adding a model server / second resident model. The classifier weights ship as a small file inside the orchestrator container.
- Dynamic re-training in production. The classifier is offline-trained from the corpus + activations buffer at dev time and shipped as committed weights.
- Replacing the aggregator with a classifier. The aggregator handles full intent extraction (tool selection + arg parsing), not just routing.
- Continued-conversation skill ownership (still tracked in `.scratch/continued-conversation-no-rewake/`).

## Decisions

### D1 — Widen `Claim` with `stored_resolved: Option<ResolvedCommand>`

**Decision:** Add a third field to `Claim`. `claim` impls that run a deterministic match store the resolved command on the claim; `dispatch` calls `claim.stored_resolved.take()` and dispatches the cached path. The existing `stored_result: Option<Result<SkillOutcome, SkillFailure>>` field stays for the default-impl backward-compat seam (unmigrated skills still cache through `try_dispatch`).

**Why:** Microseconds in runtime cost — but it removes a code smell flagged during S3.6 review. Re-running the regex twice was tolerable; carrying the resolved command on the claim is cleaner. Future skills won't have to choose between "cache the outcome (does I/O)" and "re-match (double work)."

**Alternatives considered:**

- *Add a `Box<dyn Any>` payload field* — generalises beyond `ResolvedCommand` but defeats type-safety. Rejected.
- *Make `Claim` an enum* (`Cached(SkillOutcome) | Resolved(ResolvedCommand) | Probed(Diagnostic)`) — clean but pushes a public type-shape change. Marginal benefit over the additive struct field. Considered acceptable; deferred unless future skills need more variants.
- *Re-run the regex in `dispatch` (status quo)* — works today. Costs nothing performance-wise. Rejected on clarity grounds only.

### D2 — Collapse `SkillPickerRouter` into `SkillRouter`

**Decision:** Move `SkillPickerRouter` into a private module (`crates/radiobox-orchestrator/src/skills/picker.rs` stays for the inner type, but it's no longer `pub`). Add a `SkillRouter::with_picker(advertised: &[Box<dyn Skill<_>>], cfg: PickerConfig)` builder method that constructs the picker internally. Public surface shrinks to `SkillRouter` and `RouteResult`.

The `PickerConfig` carries the bits the caller currently passes through (advertised skills, fallthrough id, voice config, classifier model path, confidence threshold).

**Why:** The picker is an implementation detail of "what to do when no skill claims." Today's caller (`server.rs`) wires up two types that are 1:1 coupled. One type, one method, less surface. Tests that need to drive the picker directly can use `cfg(test)` accessors.

**Alternatives considered:**

- *Keep both types* — works. No cost. Just more API surface than needed.
- *Move the picker into `radiobox-voice`* — premature; the picker depends on `OrchestratorContext` indirectly through the skill list, and `radiobox-voice` is the shared crate. Stays in `radiobox-orchestrator`.
- *Trait-ify the picker* (`trait PickerMechanism`) so LLM and classifier swap polymorphically — interesting, but YAGNI for now; the hybrid mechanism handles the polymorphism at runtime. Defer to a follow-up if a third picker type appears.

### D3 — Replace LLM-call picker with a learned classifier; hybrid fallback to LLM on low confidence

**Decision:** The default picker becomes a learned classifier (TF-IDF features + logistic regression as the baseline; see D4 for the candidate set). Inference target: <50 ms p95. On low classifier confidence (below a tunable threshold, e.g. 0.7), the picker falls back to the existing LLM call. Hybrid path is the safety net for novel phrasings the classifier hasn't seen.

The `RADIOBOX_SKILL_PICKER_KIND` env override (`llm | classifier | hybrid`) lets us roll back per host. Default after this change ships: `hybrid`.

**Why:** The picker prompt is dirt-simple — 4–5 skill ids, one-token output. A 4B-param LLM is massive overkill. A classifier is the right computational shape for the task. The 600 ms → <50 ms latency win compounds across every non-claim turn; for the S3.6 corpus that's ~17% of turns × 550 ms saved = ~100 ms shaved off the mean.

The hybrid fallback is the load-bearing piece. A small classifier with ~70 corpus utterances will inevitably miss on novel phrasings; without the LLM fallback, a confidence drop would route to the aggregator (slow + uses the wider tool union). Hybrid keeps today's worst-case accuracy as the floor.

**Alternatives considered:**

- *Pure classifier, no fallback* — fastest in the success case but ditches the LLM safety net. The corpus is too small (70 utterances) to confidently say the classifier won't regress on production phrasings. Rejected.
- *Pure LLM picker (status quo)* — what we have. ~600 ms tax. Rejected on perf grounds only.
- *Skip the picker entirely, send all non-claim turns to the aggregator* — that's pre-S3.5. Lost the BBC scoped latency win. Rejected.
- *Use a tiny embedding model + KNN against the labelled corpus* — see D4; this is the candidate that beats TF-IDF on novel phrasings. Considered seriously; falls under "candidate set" in D4.

### D4 — Classifier candidate set; matrix-decide the shape

**Decision:** Three candidates run in the matrix; ship the simplest that meets the bar.

| candidate | inference | model size | training | extensibility |
|---|---|---|---|---|
| **TF-IDF + LR** | <1 ms | ~50 KB JSON weights | scikit-learn or hand-tuned; offline | per-corpus retrain |
| **Embedding + KNN** | ~30 ms | ~22 MB ONNX (`all-MiniLM-L6-v2` or `bge-small`) | label corpus; no training step | per-corpus relabel only |
| **Distilled tiny transformer** | ~20 ms | ~1–5 MB | requires actual distillation pipeline | retrain on weight refresh |

Decision rule:

- **Default candidate: TF-IDF + LR.** Smallest, fastest, no model file beyond JSON weights. Try first.
- If TF-IDF regresses non-weather or weather accuracy in the matrix → fall back to **embedding + KNN** (one of `MiniLM-L6-v2` or `bge-small` via `candle` or `ort`).
- If embedding+KNN still regresses → keep the LLM picker (revert (3); ship (1) and (2)).

Embedding+KNN is the most likely winner if the corpus is too small for TF-IDF to generalise. The matrix tells us which.

**Why the cascade:** Each step up costs latency and binary size. We pay only what the accuracy requires. The decision is empirical, not a priori.

**Alternatives considered:**

- *Skip TF-IDF, go straight to embedding+KNN* — likely the eventual answer but adds a 22 MB model and a runtime dep (candle or ort) without empirical justification. Run TF-IDF first; let the data say if it's enough.
- *Train the distilled transformer* — meaningful engineering effort for a marginal win over embedding+KNN. Out of scope.

### D5 — Hybrid confidence threshold tuning

**Decision:** Initial threshold 0.7 (max-softmax for LR; cosine similarity for KNN). Matrix runs at three threshold values (`0.6`, `0.7`, `0.8`) on the chosen classifier; ship the one that maximises (correct picks at classifier path) - (LLM-fallback invocations). Operationally: each LLM fallback costs ~600 ms vs ~50 ms for a confident classifier hit, so the threshold should err on the high-confidence side to avoid paying the LLM tax unnecessarily.

**Why:** Threshold tuning is calibration, not architecture. The matrix has the data to set it correctly the first time.

### D6 — Training pipeline lives in tree, weights committed

**Decision:** Add a small offline trainer (`crates/radiobox-orchestrator/examples/train_picker.rs` or similar) that reads `sounds/manifest.toml` corpus + the live activations buffer (when present), labels each utterance by its `expected_tool` mapped to the owning skill, and fits the chosen classifier. Output: a JSON weights file checked in alongside the orchestrator (`crates/radiobox-orchestrator/data/picker_weights.json` or similar). The orchestrator loads it at boot.

No CI step retrains. Weight refresh is a manual `cargo run --example train_picker` invocation by the developer when the corpus changes meaningfully. The activations buffer feeds back live data over time; periodic retrain is a developer chore, not a deploy gate.

**Why:** This matches the existing eval matrix mechanic (corpus is in tree, results in tree). Avoids introducing CI ML infrastructure for a 50 KB JSON file. Pre-production project, single household, single developer — the ceremony isn't justified.

**Alternatives considered:**

- *In-process online training* — feedback loops, dangerous in prod, no clear win. Rejected.
- *Train on Mac Studio at deploy* — adds deploy complexity; offline train + commit is simpler.

## Risks / Trade-offs

- **[Classifier under-fits novel phrasings]** ~70 corpus utterances is small for TF-IDF; even embedding+KNN is bound by the labelled examples. → **Mitigation:** the hybrid fallback to LLM picker preserves today's accuracy as the floor. Matrix gate prevents shipping a regression. The activations buffer accumulates real production phrasings over time; retraining gradually broadens coverage.

- **[Threshold tuning matters more than expected]** Wrong threshold either over-invokes the LLM fallback (no latency win) or accepts low-confidence classifier picks (accuracy regression). → **Mitigation:** D5 runs three threshold values and picks empirically. Threshold is a runtime env override.

- **[Classifier binary size]** Embedding+KNN adds ~22 MB to the container image. → **Trade-off:** acceptable given the orchestrator image is already large (~500 MB with the LLM not bundled). 22 MB doesn't change the deploy story.

- **[Skill registration churn]** Adding a new skill to the picker requires retraining. → **Mitigation:** documented as part of "add a new LLM-using skill" workflow. Matches the existing "ship the scoped dispatch on the same day you add it to the picker" rule (memory companion to [[feedback_picker_as_overlay_not_replacement]]).

- **[Test isolation]** The classifier is global state (load weights once at boot). Tests that drive the router need either the real weights or a deterministic stub. → **Mitigation:** a `PickerConfig::stub_classifier(pick: &str)` test helper returns a fixed pick; non-classifier-path tests use it. The existing matrix harness loads real weights.

- **[Refactor (1) + (2) interferes with (3) measurement]** If matrix runs hit code with both the refactor and the classifier together, attributing a regression is harder. → **Mitigation:** matrix arms are explicit (`picker_kind=llm` runs the original LLM picker on the refactored code, isolating (3) from (1) and (2)).

- **[Hybrid picker complicates `route_path` semantics]** When the classifier defers to LLM, is the resulting pick `picker_routed` or something else? → **Decision:** stays `picker_routed`. New diagnostic field `picker_kind` distinguishes `classifier` / `classifier_fallback_llm` / `llm` in the activation row. The outer enum value is unchanged so downstream observability tooling doesn't break.

## Migration Plan

1. **Ship (1) and (2) first as a refactor commit.** Tests pass. No behavioural change. No matrix run needed.
2. **Implement TF-IDF + LR classifier behind `RADIOBOX_SKILL_PICKER_KIND=classifier`.** Train from the 68-utterance corpus. Run unit tests.
3. **Run the matrix.** Arms:
   - `picker_kind=llm` (control; matches today's behaviour)
   - `picker_kind=classifier` (pure TF-IDF + LR)
   - `picker_kind=hybrid` (TF-IDF + LR with LLM fallback @ threshold 0.7)
   - (only if TF-IDF arm regresses) `picker_kind=classifier` with embedding+KNN backend
   - (only if hybrid is the winner) three threshold values per D5
4. **Apply the decision rule.** Ship the lowest-cost arm whose accuracy matches or beats the LLM control on all three subsets (overall / weather / non-weather) AND mean picker-path latency is meaningfully below the LLM baseline.
5. **Default `RADIOBOX_SKILL_PICKER_KIND` to the shipped arm.** `laptop_vms.yml` + Pi inventory updated.
6. **UTM smoke.** Same shape as S3.6 §7: send a few utterances spanning claim / picker / aggregator paths, confirm `route_path` + `picker_kind` are correct in activations.
7. **Update `design/DESIGN.md`, `design/sequence-diagrams.md`, and `design/ROADMAP.md`** with the new picker mechanism and the matrix outcome.
8. **Archive the change.** `openspec archive router-cleanup-and-classifier-picker`.

**Rollback:** flip `RADIOBOX_SKILL_PICKER_KIND=llm` (no rebuild required). Aggregator and scoped paths unaffected. Or revert (3) entirely with a one-commit revert if the classifier proves unstable post-ship.

## Open Questions

- **Is TF-IDF enough?** The corpus has phrasings like "could you put on something funny for the drive home" → `bbc`, "what's the weather forecast today" → `weather`. TF-IDF sees these as bags of words; embedding+KNN sees semantic similarity. The matrix will decide. Best guess: embedding+KNN is the eventual winner but TF-IDF clears the bar on the in-distribution corpus.
- **Should the classifier output the `llm_fallthrough` id too?** A user utterance that doesn't fit any of the four scoped skills (e.g. "what time is it" — no skill handles that today) should land in the aggregator. The LLM picker handles this by emitting `llm_fallthrough`. The classifier should too — five output classes, not four. Resolve in implementation.
- **What does the activations buffer record when the classifier is used?** `picker_pick` stays the skill id (unchanged). Add `picker_kind` to distinguish `classifier | classifier_fallback_llm | llm`. Confirm during implementation.
- **Where does the trainer live?** `examples/train_picker.rs` keeps it co-located with the code that loads the weights. Tradeoff: examples don't run in CI. Acceptable.
