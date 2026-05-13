## Context

Today's intent pipeline (post-S2.5/S3) has three layers visible from the outside:

1. **`SkillRouter`** (`crates/radiobox-orchestrator/src/skills/mod.rs`) — walks registered skills in order, calls `try_dispatch` on each, first `Some` wins. In practice every non-fallthrough skill matches by closed-vocab regex.
2. **`LlmFallthroughSkill`** — the registered fallthrough. Calls `radiobox_voice::intent()` with the assembled aggregator (per-skill prompt fragments concatenated, per-skill tool subsets unioned).
3. **`dispatch_resolved`** (in `llm_fallthrough.rs`) — demuxes the resolved tool call back to the owning skill's handler.

The S2.5 refactor (per-skill prompt + toolset ownership) made the assembly modular, but every utterance that doesn't hit a regex still gets the *full* assembled prompt and the *full* assembled tool union. The scratch issue `routing-skill-claim-with-scoped-llm/` argues the seam is wrong: the global tool-call demux ought to be a global skill-pick, and any LLM call beyond that should be the chosen skill's responsibility with its own scoped prompt and tools.

The S3 eval matrix is the relevant empirical baseline: at this corpus size (68 utterances) and this model (`gemma4:e4b`), the assembled aggregator is doing better than naive prompt trimming. So there is no a-priori reason a scoped per-skill LLM call must win on accuracy — that's the open question this spike answers.

Constraints:
- Single resident model. `gemma4:e4b` on Mac Studio stays warm; no second model gets resident. The skill-picker reuses the same chat surface. ([[feedback_piggyback_warm_gemma]].)
- Eval-gated, like S3. The decision rule is in `tasks.md`; the matrix is the gate.
- No deployed consumers to worry about — internal refactor.
- Latency budget unchanged. Two warm short LLM calls (~300ms each) on the picker→scoped path is acceptable iff accuracy moves; we are not optimising for one-call.

## Goals / Non-Goals

**Goals:**

- Add a claim/dispatch separation to the `Skill` trait that lets a skill cheaply express "this is mine" without committing to having all the answers (and without forcing every skill to make its own LLM call). Default impl preserves today's behaviour.
- Add a skill-picker LLM router on the no-claim path that selects a skill id from one-line descriptions only — no tool schemas, no parameter extraction.
- Migrate the **weather skill only** to own its scoped LLM call (`tools=[weather_query]`, weather-only prompt). Remove weather from the global aggregator.
- Eval-matrix this against baseline. Ship the spike only if it wins or ties; otherwise revert the weather migration and revisit the trait/router scaffolding decision.
- Make the path that produced the outcome observable per turn (`rank_path` = `claimed | picker_routed | aggregator_fallthrough`).

**Non-Goals:**

- Migrating BBC, timer, shopping, now-playing, playback-control, or stop-everything to scoped LLM calls. Those stay in the aggregator. The point of the spike is to learn whether scoped calls are worth it before doing the work N more times.
- Per-skill model choice. Everyone uses `gemma4:e4b`.
- Continued-conversation interaction. The picker is stateless per turn. Multi-turn skill ownership is a separate scratch issue (`continued-conversation-no-rewake`); this spike doesn't preempt it.
- Embedding-based or vector-similarity claim heuristics. Today's regex claims keep their existing implementation. Skill-specific claim upgrades (keyword sets, slot filling) are out of scope.
- Removing `LlmFallthroughSkill` or the aggregator. Both stay; weather is the only thing that stops contributing.

## Decisions

### D1 — Two-phase `Skill` trait, default impl preserves behaviour

**Decision:** Widen the `Skill` trait with `claim(&self, &Utterance) -> Option<Claim>` and a companion `dispatch(&self, ctx, &Utterance, Claim) -> SkillOutcome|SkillFailure`. Provide a default `claim` that wraps the existing `try_dispatch` so any skill not migrated to the new model just runs as today.

**Why:** A single `try_dispatch` conflates "is this mine?" with "do the work." That collapses information the router needs. A skill that runs a fast regex check and would *want* to claim could still abstain if its handler isn't ready — surfacing the abstention as a router signal lets the skill-picker do its job. The default impl means we don't have to migrate everyone in lockstep.

**Alternatives considered:**
- *New trait `ClaimingSkill` alongside `Skill`* — splits the registry into two lists, makes the router branchy. Rejected: defaulting on the existing trait is less code.
- *Reify the existing `try_dispatch` return shape (e.g. `Option<DispatchOutcome>` with a `Claimed(Outcome)` / `ClaimedThenFailed(Failure)` / `NotMine` triple)* — gets a similar effect without adding a method. Rejected as harder to migrate one skill at a time and harder to test the claim phase in isolation.

### D2 — Skill-picker prompt sees only `{id, description}`, not tool schemas

**Decision:** The `SkillPickerRouter`'s LLM call uses a short system prompt of the form "Pick which skill should handle this utterance. Reply with one of these skill ids:" followed by `id — one-line description` for each registered claiming skill. The model emits a single token (the skill id). No tool schemas, no parameter extraction. The chosen skill then runs its own `dispatch` and is responsible for any further LLM call.

**Why:** The whole point is to break the link between number-of-tools and prompt size. If the picker saw tool schemas, the prompt would grow with the catalog and we'd be back where we started. One-liner descriptions cap the picker's prompt at O(skills) tokens, not O(tools×schema-size).

**Alternatives considered:**
- *Hybrid: descriptions + tool name hints* (option C in the scoping conversation). Rejected for the spike: more moving parts, harder to attribute failures.
- *Tool-schema picker (today's shape, made explicit)* (option B). Rejected: it's today's shape — the experiment would be a no-op.
- *Embedding similarity over descriptions* — cheaper but introduces an embedding model dependency and a second model surface. Rejected for the spike; revisit if the LLM picker wins on accuracy but loses on latency.

### D3 — Weather is the spike subject; everyone else stays in the aggregator

**Decision:** The aggregator continues to contribute BBC, timer, shopping, now-playing, playback-control, stop-everything. Weather is the only skill that opts into the scoped path. The aggregator is the final fallthrough after the picker; the picker may pick the aggregator-id as one of its options (representing "I don't know — let the existing path handle it") OR weather (representing "this is weather"). For the spike, those are the only two picker outputs because every other skill is regex-claimed.

**Why:** Weather has properties that make it a clean test: (a) its tool surface is one tool (`weather_query`), so the scoped prompt is small and unambiguous; (b) it has no playback side effects — failure is a wrong spoken answer, not a wrong audio stream; (c) the S3 corpus already contains weather-shaped utterances (`whats-the-weather.wav`, `weather-in-zurich.wav`, etc.); (d) `quieter.wav` mis-routing to weather is the *worst* known failure of the current aggregator, so we have a clear case the scoped path should resolve (or fail visibly).

**Alternatives considered:**
- *BBC as spike subject* — biggest tool surface, most baked-in. Bad choice for a first migration.
- *Shopping list* — small surface, but the eval corpus has fewer shopping utterances; less signal.
- *Timer* — many tool variants (`start/cancel/pause/extend/query`), shopping the picker-then-scoped path twice over. Too much surface to attribute results from.

### D4 — Two paths coexist behind a feature flag for the eval matrix

**Decision:** Introduce `RADIOBOX_SKILL_PICKER` (env flag, default `0`). Off → today's behaviour exactly (regex claims → aggregator). On → claim phase → picker on no-claim → either weather scoped or aggregator. The matrix runs both arms; the flag stays in tree at least one release after the spike ships, then collapses to "always on" or "removed entirely" depending on outcome.

**Why:** S3 taught us that "ship behind a flag, gate on the matrix" is the pattern that scales. It also keeps the rollback path trivial — flip the env var.

**Alternatives considered:**
- *Hard-cutover with a revert plan if matrix loses* — more painful rollback if late issues surface.
- *Build/cfg flag* — needs a rebuild to toggle; eval matrix wants runtime switching.

### D5 — Skill-picker uses the existing warm chat surface, not a new endpoint

**Decision:** The picker hits Ollama at the same URL with the same model as the aggregator, via `radiobox_voice` (or a thin sibling helper). No second resident model.

**Why:** Per [[feedback_piggyback_warm_gemma]] — no second resident model on Mac Studio. The picker is a short prompt; reusing the warm `gemma4:e4b` keeps the keep-alive cadence working and avoids loading anything new.

### D6 — `rank_path` observability

**Decision:** Extend the per-turn diagnostic record (the activations row already records `rank_path` for entity ranking) with a parallel `route_path` field: `claimed | picker_routed | aggregator_fallthrough` (and on `picker_routed`, the picker's pick). Wire it through `OrchestratorContext` so the activations buffer captures it.

**Why:** The matrix needs per-turn attribution to interpret failures. Without it, a regression looks like "the aggregator got worse" when it might be "the picker routed wrong."

## Risks / Trade-offs

- **[Latency on the picker→scoped path]** Two warm short LLM calls instead of one. Even at `gemma4:e4b` warm-short ≈ 300ms each, that's a ~300ms hit on the no-claim path. → **Mitigation:** the no-claim path is already the slowest one (it's the path that runs the LLM at all). Watch `route_path=picker_routed` p95 latency against today's fallthrough p95 in `latency-observability`; if the spike adds >500ms p95 with no accuracy gain, the matrix loses on the wall-clock criterion even if it ties on accuracy.

- **[Picker emits a bad skill id]** The model could emit something not in the option set, or pick weather for a non-weather utterance. → **Mitigation:** parse the picker output strictly — anything that isn't one of the offered ids falls through to the aggregator. Treat that case the same as "no claim and no picker pick." Track the rate (`picker_invalid_response`) as a matrix-level diagnostic.

- **[Weather scoped path under-performs aggregator]** Plausible if the aggregator's cross-skill rules are doing useful work for weather (e.g. "bare 'stop' is playback_control" implicitly biases against weather mis-routes). → **Mitigation:** this is exactly what the matrix measures. If weather-shaped utterances drop, revert the weather migration. Keep the trait+router scaffolding only if there's evidence the picker selects correctly even when the dispatch is the aggregator (i.e. value in the *seam* even when the *scoped call* loses).

- **[The spike "tying" hides which half is doing the work]** If overall accuracy is unchanged, we can't tell if the picker is correct and weather scoped is correct, or if both are equally wrong. → **Mitigation:** matrix includes per-skill subset accuracy. We assert separately on (weather subset) and (non-weather subset). A 0-net but signed-different change still loses, because it adds latency.

- **[`claim()` becoming a place for slow non-LLM work]** The contract says claim is cheap. Future skills could be tempted to do an embedding lookup or a structured-data probe there. → **Mitigation:** the spec for the new `skill-routing` capability mandates "cheap, deterministic, no network." A test asserts mean claim wall-clock < 5ms across the corpus.

- **[Picker decision is one-token; gemma might hedge]** Models occasionally emit explanations rather than tool ids when prompted. → **Mitigation:** prompt structure mirrors the ranker's pattern (single allowed-id output, examples in-prompt). The ranker has been deterministic at temperature=0 on the corpus (S3 found this); precedent supports the choice. Treat any non-id output as invalid (above).

## Migration Plan

1. Land the trait widening with default impls — zero behavioural change, all tests still pass with flag off.
2. Land `SkillPickerRouter` (off by default) and `route_path` activations field.
3. Migrate weather to scoped, gated behind the same flag.
4. Run the eval matrix on laptop Ollama (warm `gemma4:e4b`, temperature=0, N=1 per arm — S3 established determinism).
5. Apply the decision rule in `tasks.md`. If win/tie:
   - Default the flag to `on` in the orchestrator's `ServerState` boot.
   - Update `speech-understanding` spec delta to reflect the new normal.
   - Plan S4 (Spotify) and S5 (weather is already done) with the scoped-skill shape as the default.
6. Rollback: flip the env flag to `0`. Code stays compiled; one config change reverts behaviour.

## Open Questions

- **Should the picker option set include `aggregator_fallthrough` as a literal id, or should "no good pick" be implicit?** Lean toward explicit (`route_path` shows when the picker chose to defer rather than guessed wrong). Resolve during implementation.
- **Does the weather scoped prompt need the `SHARED_FOOTER` rules (bare-stop disambiguation, wake-phrase rule, heard_text contract)?** The wake-phrase rule and `heard_text` contract are universal; the bare-stop rule is irrelevant once weather is the only tool on offer. Lean toward keeping wake-phrase + `heard_text`, dropping bare-stop. Confirm via the matrix.
- **If the matrix ties exactly (e.g. -1 vs baseline overall but +1 on weather subset due to `quieter.wav`)?** This is the edge case S3 also hit. The decision rule in `tasks.md` resolves it: ship if and only if weather subset improves AND non-weather subset does not regress.
