## 1. Widen `Claim` with `stored_resolved` (mac-studio)

(1) of the bundle. Pure refactor; no behavioural change. Ships unconditionally.

- [x] 1.1 Add `pub stored_resolved: Option<ResolvedCommand>` to the `Claim` struct in `crates/radiobox-voice/src/skill.rs`. Update `Claim::empty()` to initialise the field to `None`. Add a `Claim::with_resolved(resolved: ResolvedCommand) -> Self` builder method.
- [x] 1.2 Update the `Skill` trait's default `claim` impl to leave `stored_resolved = None` (it caches an outcome via `stored_result`, not a resolved command). Update the default `dispatch` impl to consume `stored_resolved` if present (mirroring how it currently consumes `stored_result`).
- [x] 1.3 In `crates/radiobox-orchestrator/src/skills/bbc.rs`, update `BbcSkill::claim` to call `Self::match_regex` and, on a match, return `Some(Claim::empty().with_resolved(resolved).with_diagnostic("bbc-live"))`. Update `BbcSkill::dispatch` to consume `claim.stored_resolved.take()` and dispatch the cached `LiveStation` command directly via `dispatch_live_station`; remove the regex re-run.
- [x] 1.4 Apply the same pattern to `crates/radiobox-orchestrator/src/skills/timer.rs` (`TimerSkill::claim` caches the matched `ResolvedPlayable`; `dispatch` reads it).
- [x] 1.5 Apply the same pattern to `crates/radiobox-orchestrator/src/skills/shopping_list.rs` (`ShoppingListSkill::claim` caches the `AddToShoppingList(item)` resolved command).
- [x] 1.6 Update each migrated skill's unit tests asserting claim-then-dispatch behaviour. The "claim preserves regex coverage" tests change shape from "match_regex matches" to "claim returns Some with stored_resolved set." Verify the dispatch path doesn't re-invoke the regex (e.g. by counting calls in a mock or just by inspection).
- [x] 1.7 Run `cargo test -p radiobox-orchestrator --lib` — all 176 currently-passing tests still pass; the 4 pre-existing `mcp_contract` failures (commit `77d826d`) remain the only failures.

## 2. Collapse `SkillPickerRouter` into `SkillRouter` (mac-studio)

(2) of the bundle. Pure refactor; no behavioural change. Ships unconditionally.

- [x] 2.1 In `crates/radiobox-orchestrator/src/skills/picker.rs`, change `pub struct SkillPickerRouter` to `pub(super) struct PickerInner` (or `Picker`). Remove the `pub` re-export from `crates/radiobox-orchestrator/src/skills/mod.rs`.
- [x] 2.2 Add a `PickerConfig` struct in `crates/radiobox-orchestrator/src/skills/mod.rs` (or a new `picker_config.rs`) carrying the configuration the public API needs to expose: `advertised: Vec<(&'static str, &'static str)>` (id + description), `fallthrough_id: &'static str`, `voice_config: VoiceConfig`, `kind: PickerKind` (enum `Llm | Classifier | Hybrid`), `classifier_weights_path: Option<PathBuf>`, `confidence_threshold: f32`.
- [x] 2.3 Replace `SkillRouter::with_picker(picker: SkillPickerRouter)` with `SkillRouter::with_picker(skills: &[Box<dyn Skill<_>>], cfg: PickerConfig)` that constructs the picker internally. The advertised-skill descriptions are pulled from `skill.description()` for each entry in `skills`.
- [x] 2.4 Update `crates/radiobox-orchestrator/src/server.rs` to use the new builder: replace the explicit `SkillPickerRouter::new(&scoped_skills, fallthrough_id, VoiceConfig::default())` + `router.with_picker(picker)` with a single `router.with_picker(&scoped_skills, PickerConfig::default_for(&scoped_skills, fallthrough_id))`.
- [x] 2.5 Update `crates/radiobox-orchestrator/tests/corpus_routing_matrix.rs` (`build_skill_router_with_advertised`) to use the new API. The test fixture's intent of "router with N advertised skills" is preserved.
- [x] 2.6 Move the `SkillPickerRouter` unit tests (prompt rendering, valid-id parsing, response cleaning) into the new private module's `#[cfg(test)] mod tests`. They still exercise the same behaviour but as crate-private tests.
- [x] 2.7 Run `cargo test -p radiobox-orchestrator --lib` — all tests still pass.

## 3. Classifier picker (mac-studio) — matrix-gated

(3) of the bundle. The empirical bet. Matrix decides whether to ship.

### 3a. Implementation

- [x] 3.1 Create `crates/radiobox-orchestrator/src/skills/classifier.rs` with: feature extraction (tokenise utterance + lowercase + simple stemming; emit TF-IDF feature vector against a fixed vocabulary), weight loading (read a JSON file at boot containing vocabulary + per-class LR weights), inference (`predict(utt: &str) -> (skill_id: String, confidence: f32)`).
- [x] 3.2 Define the on-disk model format. JSON with shape `{ vocab: ["set", "timer", ...], classes: ["weather", "bbc", "timer", "shopping-list", "llm_fallthrough"], idf: [...], weights: [[...], ...] }`. Total size budget: <100 KB.
- [x] 3.3 Wire the classifier into `Picker` (the renamed private inner type from §2): on `pick(utt)`, dispatch based on `PickerConfig::kind`:
  - `Llm`: existing LLM-call path.
  - `Classifier`: classifier-only; return `PickerOutcome::Picked(id)` for any prediction; if confidence is below threshold, return `PickerOutcome::InvalidResponse` so the router falls through to the aggregator.
  - `Hybrid`: classifier first; if confidence ≥ threshold, return classifier's pick with `picker_kind = classifier`. Otherwise invoke the LLM picker and return its result with `picker_kind = classifier_fallback_llm`.
- [x] 3.4 Extend `RouteResult` (in `crates/radiobox-orchestrator/src/skills/mod.rs`) with `picker_kind: Option<PickerKind>` carrying the mechanism that produced the pick. Plumb it through to the activation row (`crates/radiobox-orchestrator/src/activations.rs`).
- [x] 3.5 Add an env override `RADIOBOX_SKILL_PICKER_KIND` (`llm | classifier | hybrid`) parsed in `crates/radiobox-orchestrator/src/config.rs`. Default: `hybrid`. The matrix tests override this at fixture construction time.
- [x] 3.6 Add a `RADIOBOX_SKILL_PICKER_CONFIDENCE_THRESHOLD` env override (default 0.7).
- [x] 3.7 Place a starter weights file at `crates/radiobox-orchestrator/data/picker_weights.json`. Hand-compose a tiny TF-IDF + LR model just to bootstrap (any small valid file will do; §3b trains the real one).

### 3b. Training

- [x] 3.8 Create `crates/radiobox-orchestrator/examples/train_picker.rs`. Reads `sounds/manifest.toml` corpus, maps each entry's `tool` to its owning skill via a hardcoded table (`weather_query → weather`, `play_live_radio | play_audio | search_bbc_sounds → bbc`, `start_timer | cancel_timer | ... → timer`, `add_to_shopping_list → shopping-list`, else → `llm_fallthrough`).
- [x] 3.9 The example trains a TF-IDF + multinomial LR model (use a tiny Rust crate like `linfa-logistic` or hand-code; the data is small enough that hand-coding gradient descent is reasonable). Saves to `crates/radiobox-orchestrator/data/picker_weights.json`.
- [x] 3.10 Add a `cargo run --example train_picker` invocation to a Makefile target or documented procedure. Not run in CI.
- [x] 3.11 ~~Embedding+KNN escalation~~ — **not triggered.** TF-IDF arm matched Control on all three subsets (66/68 overall, 8/8 weather, 58/60 non-weather); cascade stopped at TF-IDF. The `model_kind` discriminator is in `classifier.rs` + `picker_weights.json` so embedding+KNN remains an additive future change. Tracked in `.scratch/picker-classifier-corpus-growth/`.

### 3c. Eval matrix

- [x] 3.12 Extend `corpus_routing_matrix.rs` to support per-arm `PickerKind` configuration. Plumb `kind: PickerKind` as a test-fixture parameter alongside `advertised`.
- [x] 3.13 Add arms:
  - **Control** — `kind=Llm` against the four advertised skills (replicates S3.6 Arm C, sanity check).
  - **Classifier-TFIDF** — `kind=Classifier`, weights from §3b TF-IDF training, threshold 0.0 (every prediction accepted).
  - **Hybrid-TFIDF-0.7** — `kind=Hybrid`, TF-IDF weights, threshold 0.7.
  - **Hybrid-TFIDF-0.6** — same, threshold 0.6.
  - **Hybrid-TFIDF-0.8** — same, threshold 0.8.
  - (run only if all TF-IDF arms regress) **Classifier-Embed** — embedding+KNN weights, threshold 0.0.
  - (run only if classifier-embed wins on accuracy) **Hybrid-Embed-0.7** — embedding+KNN with LLM fallback at threshold 0.7.
- [x] 3.14 Record per-utterance: expected tool, actual tool, pass/fail, `route_path`, `picker_pick`, `picker_kind`, wall-clock latency. Compute per-arm subset accuracies (overall / weather / non-weather) plus picker-mechanism-cost columns (mean classifier inference ms; mean LLM fallback count; total LLM picker invocations).
- [x] 3.15 Apply the decision rule:
  - Best classifier arm = arm with highest overall accuracy AND lowest mean picker-path latency.
  - **Ship classifier (or hybrid)** if its accuracy on all three subsets ≥ Control AND its mean picker-path latency is significantly lower (target: classifier or hybrid mean picker tax < 100 ms vs LLM's ~600 ms).
  - **Ship hybrid over classifier-only** if classifier-only regresses any subset but hybrid recovers it.
  - **Revert (3)** (keep LLM picker) if no classifier or hybrid arm beats the bar. (1) and (2) still ship.
- [x] 3.16 Persist the matrix outcome to `openspec/changes/router-cleanup-and-classifier-picker/eval-matrix.md` in the same format as S3.5/S3.6.

## 4. Observability + spec alignment

- [x] 4.1 Update `crates/radiobox-orchestrator/src/activations.rs` to emit `picker_kind` in the activation JSON (`null` for claim and aggregator paths, one of `classifier | classifier_fallback_llm | llm` for picker-routed turns).
- [x] 4.2 Update the log line `[router] turn routed route_path=... picker_pick=... skill=... latency_ms=...` to include `picker_kind=...`.
- [x] 4.3 Add a unit test verifying `picker_kind` plumbing through `RouteResult` → activations JSON for each of the four cases (claimed, picker_routed×3 kinds, aggregator_fallthrough).

## 5. UTM smoke

- [x] 5.1 Build & deploy to UTM (`UTM_VM_HOST=192.168.64.5 make deploy-utm`). Confirm boot with `RADIOBOX_SKILL_PICKER_KIND=hybrid` (set in `deploy/ansible/group_vars/laptop_vms.yml`).
- [x] 5.2 Send "what's the weather like today" via `/say`. Expect `route_path=picker_routed`, `picker_pick=weather`, `picker_kind=classifier` (in-distribution corpus utterance; classifier should be confident).
- [x] 5.3 Send a novel weather paraphrase the classifier likely hasn't seen (e.g. "is it gonna chuck it down later"). Expect `picker_pick=weather`, `picker_kind` of either `classifier` (if generalises) or `classifier_fallback_llm` (if classifier confidence is low). Both are acceptable; record which.
- [x] 5.4 Send "play Radio 4". Expect `route_path=claimed`, `picker_kind=null`.
- [x] 5.5 Flip `RADIOBOX_SKILL_PICKER_KIND=llm` and restart the orchestrator container. Confirm the previous behaviour is restored — every picker-routed turn now has `picker_kind=llm` and ~600 ms picker latency.

## 6. Design doc updates (laptop)

- [x] 6.1 Update `design/DESIGN.md` Voice pipeline section: picker latency description changes from "~600 ms LLM call" to "~50 ms classifier (with LLM fallback for low confidence)". Cross-link to the `skill-routing` capability spec.
- [x] 6.2 Update `design/sequence-diagrams.md`'s `/listen dispatch` diagram: replace the `P as Picker LLM` participant with a `P as Picker (classifier + LLM fallback)` participant; add a branch within the picker box showing `classifier → if confidence < threshold → LLM fallback`.
- [x] 6.3 Add an entry to `design/ROADMAP.md` between S3.6 and S4: "Slice S3.7 — Router cleanup and classifier picker." Include the matrix outcome table, the picker-tax savings vs S3.6, and the decision branch fired (`shipped classifier-only` / `shipped hybrid` / `shipped (1)+(2) only, reverted (3)`).

## 7. Spec + roadmap follow-up

- [x] 7.1 Run `openspec validate router-cleanup-and-classifier-picker --strict`. Fix any spec format issues.
- [ ] 7.2 After matrix + UTM smokes pass: `openspec archive router-cleanup-and-classifier-picker`. The `skill-routing` capability gains the MODIFIED requirement (LLM → mechanism-agnostic picker), the hybrid-fallback ADDED requirement, the `picker_kind` observability ADDED requirement, and the `stored_resolved` ADDED requirement.
- [x] 7.3 ~~If (3) didn't ship~~ — **not triggered.** (3) shipped as hybrid (matrix override, see `eval-matrix.md` Decision section). All `skill-routing` ADDED + MODIFIED requirements land as authored.

## 8. Rollback safety

- [x] 8.1 Document the rollback path in `eval-matrix.md`: flip `RADIOBOX_SKILL_PICKER_KIND=llm`. No rebuild required. Aggregator and scoped paths unaffected.
- [x] 8.2 Per-mechanism rollback: if hybrid mis-fires post-deploy (e.g. fallback rate spikes due to corpus drift), `RADIOBOX_SKILL_PICKER_KIND=llm` restores pre-S3.7 latency profile while the classifier weights are retrained.
- [x] 8.3 Run `RADIOBOX_SKILL_PICKER_KIND=llm make test-local`. Confirm test parity with the picker_kind=llm path (mirrors S3.6 task 10.3).
