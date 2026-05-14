## Why

S3.6 (`scoped-dispatch-bbc-timer-shopping`, archived 2026-05-14) shipped scoped dispatch for the four LLM-using skills and proved the picker-overlay shape works end-to-end. The matrix outcome surfaced three follow-up items that are too narrow to justify their own change each but worth bundling:

1. **Code smell** — the `Claim` struct can't carry a `ResolvedCommand`, so `BbcSkill`/`TimerSkill`/`ShoppingListSkill` each run their regex twice (once in `claim`, once in `dispatch`). Microseconds in cost; clarity in pain.
2. **API duplication** — `SkillRouter` already holds an `Option<SkillPickerRouter>` and orchestrates the claim/picker/scoped/aggregator dance. The picker as a separate public type adds surface without adding capability.
3. **Picker latency tax** — the S3.6 matrix shows the LLM picker call costs ~600ms on every non-claim turn. For Arm C (the just-shipped state) this added 333ms to the mean vs the pre-S3.5 baseline (Arm A). The picker is doing trivially classifiable work — short text in, one of five labels out — and an on-device classifier can do it in <50ms.

Phase 3 (containers landed). This is an internal orchestrator factoring change on top of S3.6; no Pi or deployment shape changes.

## What Changes

- **(1) Drop the double-regex.** Add `stored_resolved: Option<ResolvedCommand>` to the `Claim` struct in `radiobox-voice`. Migrated skills' `claim` stashes the resolved command; their `dispatch` reads it instead of re-running the regex. The current pattern (regex in claim returns `Some(Claim::empty())`, regex in dispatch returns `Some(resolved)`) collapses to a single regex run.
- **(2) Collapse `SkillPickerRouter` into `SkillRouter`.** Make the picker a private field/sub-module of `SkillRouter`. Single public `route(utt) -> RouteResult` method. Picker construction moves inside `SkillRouter::with_picker(advertised_skills, config)`. Existing call sites in `server.rs` and the corpus matrix harness update to the new API.
- **(3) Replace the LLM-call picker with a learned classifier.** A small in-process classifier (TF-IDF + logistic regression as the baseline; embedding+KNN as the upgrade path if the baseline regresses) takes the utterance text and emits one of `{weather, bbc, timer, shopping-list, llm_fallthrough}`. Inference target: <50ms p95 on Pi-class compute. The LLM picker call goes away on the warm path; the LLM gemma surface is reserved for scoped dispatches and the aggregator. Hybrid safety net: if the classifier's confidence is below a threshold, fall back to the LLM picker (preserving today's accuracy on novel phrasings while making 90%+ of cases instant).
- **Matrix-gate (3) only.** (1) and (2) are pure refactors with no behavioural change — they ship unconditionally and don't need the matrix. (3) is the empirical bet. Decision rule mirrors S3.6: ship if classifier-only Arm matches or beats LLM-picker Arm on all three subsets (overall / weather / non-weather) AND the classifier's mean latency is significantly below the LLM picker's (~600ms target → <50ms). Hybrid Arm runs if classifier-only Arm regresses; ship hybrid if it passes. Otherwise revert (3) and keep the LLM picker.
- **Spec update.** `skill-routing` capability's picker requirement changes from "LLM call returning one token" to "classifier call returning one label" (the picker's nature, not its contract). The picker-scope and aggregator-safety-net invariants are unchanged.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `skill-routing`: the existing requirement that frames the picker as an LLM call generalises to "a classifier" (LLM picker becomes one implementation; learned classifier becomes the default). Picker-scope and aggregator-safety-net invariants codified in S3.6 stay unchanged. One MODIFIED requirement plus one ADDED scenario for the classifier-confidence-fallback behaviour.

## Impact

- **Code:**
  - `crates/radiobox-voice/src/skill.rs` — add `stored_resolved: Option<ResolvedCommand>` to `Claim`.
  - `crates/radiobox-orchestrator/src/skills/{bbc,timer,shopping_list,playback_control,...}.rs` — claim returns `Some(Claim { stored_resolved: Some(resolved), ... })`; dispatch reads `claim.stored_resolved.take()` instead of re-running the regex.
  - `crates/radiobox-orchestrator/src/skills/picker.rs` → merged into `mod.rs` as `SkillRouter`'s private picker subcomponent. The public `SkillPickerRouter` type is removed.
  - `crates/radiobox-orchestrator/src/skills/classifier.rs` (new) — the classifier itself: feature extraction, weights, inference. Trained offline from the corpus + activations buffer; weights checked in as a small data file (`.json` or `.bin`, <100KB).
  - `crates/radiobox-orchestrator/src/server.rs` — single `SkillRouter::new` call; picker config (advertised skills + classifier model path + confidence threshold) moves inside.
  - `crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs` — extend to support arms with `picker_kind=llm | classifier | hybrid`.
  - A small offline training binary or test in `radiobox-orchestrator` that re-trains the classifier from the corpus when the corpus changes (single command, committed weights).
- **Specs:** `skill-routing` MODIFIED (one requirement adjusted, one scenario added).
- **APIs:** no external API changes. The activations buffer's `picker_pick` field stays the same (skill id string); the underlying mechanism just got cheaper. A new diagnostic field `picker_kind: "classifier" | "classifier_fallback_llm" | "llm"` could land in the activation row to support evaluating classifier coverage post-ship; defaulted to `"classifier"` after this change.
- **Config:** `RADIOBOX_SKILL_PICKER_KIND` env override (`llm | classifier | hybrid`) lets us roll back per-host without rebuild. Defaults to `hybrid` if (3) ships, `llm` if it doesn't.
- **Design docs:** `design/DESIGN.md` Skills section + Voice pipeline section update to reflect the picker as "classifier call, ~50ms" rather than "LLM call, ~600ms". `design/sequence-diagrams.md` /listen diagram updates the `P` participant label.
- **Deployment:** the classifier weights ship as a file in the orchestrator container image; no model server, no new service. Same Ollama instance, same `gemma4:e4b` warm chat surface for scoped + aggregator paths.
- **Phase:** Phase 3 (on-VM containers). Internal orchestrator factoring on top of S3.6.
- **Risk:** the dominant risk is (3) under-performing — a tiny classifier with 70 corpus utterances + ongoing activations may not match gemma's robustness on novel phrasings. Mitigations: the hybrid fallback (classifier ⇒ low-confidence ⇒ LLM picker) preserves today's accuracy as a floor; the matrix gate prevents a regression from shipping; the env flag enables per-host rollback. (1) and (2) carry no behavioural risk.
- **Sizing:** ~3 days. ~0.5 day for (1) and (2) (mechanical refactor with green tests). ~1 day for (3) implementation (TF-IDF feature extraction + weight loading + inference; minimal training script). ~1 day matrix run (3-4 arms: LLM baseline, classifier-only, hybrid, possibly an alternate classifier shape) + write-up. ~0.5 day design doc updates + spec archive.
