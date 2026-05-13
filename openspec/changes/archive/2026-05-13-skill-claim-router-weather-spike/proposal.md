## Why

The orchestrator's intent step is one fat LLM call against the union of every skill's tool schema. Every new capability widens what every utterance has to consider — a token cost and an accuracy cost. S3's eval matrix showed `gemma4:e4b` is phrasing-sensitive at this scale (the wholesale prompt+schema diet went neutral-to-negative; we shipped P-mini). The scratch issue `routing-skill-claim-with-scoped-llm/` proposes inverting control: skills claim cheaply, an LLM router picks a skill on no-claim, and each skill owns its own scoped LLM call.

This proposal is a **spike, not a refactor**. It does the smallest thing that answers the open question "is pick-a-skill + scoped per-skill LLM actually cheaper/more accurate than today's pick-a-tool?" before we commit to migrating BBC, timer, shopping, etc. The vehicle is the weather skill: it already takes one weather-only tool, it's INFO-shaped (no playback side effects), and the existing eval corpus has weather-shaped utterances we can score against the baseline.

This sits between Slice S3 (done) and S4 (Spotify) in the roadmap. If the spike wins, it informs how S4 lands (a new skill ships as a self-contained module with its own LLM call). If it loses or ties, we keep today's aggregator and the architecture conversation closes with data.

## What Changes

- Add a **two-phase Skill trait**: `claim(utt) → Option<Claim>` (cheap, no LLM) and `dispatch(ctx, utt, claim) → Outcome`. Existing skills get a default `claim()` that wraps their current regex/keyword check, so behaviour is preserved without touching every skill.
- Add a **`SkillPickerRouter`**: when no skill claims, a small LLM call picks a skill id from one-line descriptions only (no tool schemas, no parameter extraction). The picked skill then runs its own `dispatch()`. The existing `LlmFallthroughSkill` (global tool-call aggregator) stays in place as the final fallthrough — both paths coexist behind a config flag.
- **Migrate weather** to own its scoped LLM call: `WeatherSkill::dispatch` calls `radiobox_voice` with a weather-only system prompt and `tools=[weather_query]` only. The weather entry in the global aggregator is removed; the orchestrator routes weather through the new path only.
- Add an **eval-matrix decision gate** identical in spirit to S3: run the 68-utterance corpus through (A) baseline = today, (B) spike = weather scoped path active, skill-picker on no-claim. Ship only if (B) ≥ (A) overall AND weather-shaped utterances are ≥ baseline. If it ties or loses, revert the weather migration and keep the trait+router scaffolding (or revert that too — decision is in `tasks.md`).
- The skill-picker LLM uses the **already-warm `gemma4:e4b`** on Mac Studio (no second resident model) — per [[feedback_piggyback_warm_gemma]] — via a tiny prompt that asks for a single skill id.

## Capabilities

### New Capabilities
- `skill-routing`: the contract for how an utterance is routed to exactly one skill. Covers the claim phase (no LLM), the skill-picker phase (LLM picks a skill id from one-liner descriptions), and the dispatch phase (the picked skill owns whether and how it calls an LLM internally). Carves out behaviour that today lives implicitly across `SkillRouter`, `LlmFallthroughSkill`, and the global tool schema union.

### Modified Capabilities
- `speech-understanding`: today's spec requires the LLM intent prompt + tool list be assembled from per-skill registrations and routed as a single tool call (the S2.5 contract). This change adds the option of a skill running its own LLM call with a scoped prompt + tool subset, which is currently forbidden by `Tool schema is the single source of truth` (read narrowly) and `LLM intent prompt and tool list are assembled from per-skill registrations` (which implies one assembly per turn). Delta SHALL clarify: the assembled aggregator remains for unclaimed-and-skill-picker-selects-fallthrough utterances, but a claimed skill MAY make its own scoped LLM call with only its own prompt fragment and tool subset.

## Impact

- **Code:**
  - `crates/radiobox-voice/src/skill.rs` — add `claim(&self, &Utterance) -> Option<Claim>` to `Skill` with a default impl; widen `try_dispatch` semantics or add a `dispatch(claim)` companion.
  - `crates/radiobox-orchestrator/src/skills/mod.rs` — `SkillRouter` walks claim first; new `SkillPickerRouter` runs on no-claim with the existing `LlmAggregate` as the ultimate fallthrough.
  - `crates/radiobox-orchestrator/src/skills/weather.rs` — owns its LLM call; reads `radiobox_voice` directly with a weather-only prompt + `tools=[weather_query]`.
  - `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs` — weather tool removed from the assembled aggregate; weather prompt fragment removed.
  - `crates/radiobox-voice/tests/eval_corpus.rs` — add a spike-arm runner alongside today's baseline runner.
- **Config:** one env flag `RADIOBOX_SKILL_PICKER` (default off) to switch between today's pure-aggregator path and the spike path. Lets us A/B without ripping anything out.
- **APIs:** no external API changes. The orchestrator's `/listen` and `/say` envelopes are unchanged. The activations buffer gets an extra diagnostic field `rank_path` (analogous to today's `rank_path=llm_ranked`) recording which path produced the outcome: `claimed | picker_routed | aggregator_fallthrough`.
- **Specs:** new `skill-routing` capability; small delta to `speech-understanding`.
- **Deployment:** no change. Single Ollama model (`gemma4:e4b`), single orchestrator binary. The skill-picker is one extra short prompt on the no-claim path.
- **Phase:** Phase 3 (containers landed); this is internal orchestrator factoring. Spec terms only — no tier or VPN changes.
- **Risk:** two LLM calls on the no-claim-then-scoped path (picker + scoped). Acceptable iff the matrix shows accuracy wins; latency budget is `gemma4:e4b` warm short prompt ≈ 200-400ms, doubled. Watched in `latency-observability`.
