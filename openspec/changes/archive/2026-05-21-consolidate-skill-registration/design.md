## Context

The `Skill` trait in `crates/radiobox-voice/src/skill.rs` defines the per-skill surface (`id`, `claim`, `dispatch`, `system_prompt_fragment`, `tool_subset`). The orchestrator wires concrete skills into three lists at boot in `crates/radiobox-orchestrator/src/server.rs`:

1. `skill_list` (server.rs:250-293) — the ordered claim-phase walk; registration order *is* claim precedence.
2. `scoped_skills` (server.rs:323-331) — the picker's advertised set (the ids the picker LLM is allowed to return).
3. `build_llm_aggregate()` (skills/mod.rs:78-92) — the aggregator's tool union, with its own ordering for prompt-section assembly.

Adding `MathsSkill` recently required edits in all three sites. The aggregator-safety-net invariant from the `skill-routing` capability ("never remove a picker-routed tool from the aggregator") is currently enforced by code review and the memory `feedback_picker_as_overlay_not_replacement`, not by the type system.

## Goals / Non-Goals

**Goals:**
- One source of truth per skill for its three routing properties (`claims_via_regex`, `picker_advertised`, `aggregator_advertised`) plus its ordering constraint.
- The aggregator-safety-net invariant becomes a construction-time check, not a comment.
- Adding a skill is a one-file change (new `skills/foo.rs` with manifest + impl).
- All existing routing behaviour preserved byte-for-byte — `assembled_prompt_matches_pre_s25_baseline` and the picker/router tests continue to pass without changes.

**Non-Goals:**
- Changing what any skill does, what tools it advertises, or what its picker description says.
- Changing the wire format of the picker prompt or the aggregator's system prompt (the snapshot test guards this).
- Refactoring `OrchestratorContext` to be narrower than `Arc<ServerState>` — that's a separate deepening candidate.
- A plugin system / dynamic skill loading — manifests stay compile-time.

## Decisions

### 1. Manifest lives on the `Skill` trait as a `&'static SkillManifest` method

Add to `radiobox_voice::skill::Skill`:

```rust
pub struct SkillManifest {
    /// True iff the skill's `claim` does cheap regex matching and may
    /// return Some(...) before the picker/aggregator run.
    pub claims_via_regex: bool,
    /// True iff the picker LLM should be offered this skill's id.
    pub picker_advertised: bool,
    /// True iff this skill's tool_subset + prompt fragment go into the
    /// aggregator's union.
    pub aggregator_advertised: bool,
    /// Skill ids this skill MUST be registered before. Used for claim
    /// precedence; empty for skills that don't care.
    pub before: &'static [&'static str],
}

pub trait Skill<Ctx: SkillContext>: Send + Sync {
    fn id(&self) -> &'static str;
    fn manifest(&self) -> &'static SkillManifest;
    // ... existing methods unchanged
}
```

**Alternatives considered:**
- *Separate `OrchestratorSkillManifest` keyed by skill id in `radiobox-orchestrator`.* Rejected: keeps the manifest physically distant from the impl, so the "three places to update" problem reappears as "two places."
- *Const-fn returning a manifest by value.* Rejected: returning `&'static` lets the registry hold borrowed manifests cheaply and inspect them without cloning.

**Why on the trait, not as an attribute macro:** the project rule (`feedback_no_overengineering`) says don't build infrastructure when a trait method does the job. No proc-macro dependency.

### 2. Ordering uses `before: &[&str]` with a topological sort, not numeric priorities

Each skill declares the ids it must precede:

```rust
// PlaybackControlSkill:
manifest: &SkillManifest {
    claims_via_regex: true,
    picker_advertised: false,
    aggregator_advertised: true,
    before: &["bbc", "spotify"],
}
```

The registry topologically sorts the registered skills; ties broken by registration order (the order they were passed in).

**Alternatives considered:**
- *Numeric `priority: i32`.* Simpler, but the meaning of "10 vs 20" lives nowhere; every new skill becomes a coordination question. `before` ties the constraint to the *reason* (NowPlaying before Spotify because "what's playing on spotify" must not get stolen).
- *Hard-coded order in the registry.* That's what we have today — the thing we're trying to delete.

Topological sort with N≤20 is trivially cheap (no perf concern). A cycle or a `before` reference to an unknown id panics at construction.

### 3. Aggregator-safety-net invariant enforced at construction

`SkillRegistry::build(...)` panics if any registered skill has `picker_advertised: true && aggregator_advertised: false`. The panic message names the skill and the rule:

```
skill `weather` is picker_advertised but not aggregator_advertised —
violates the aggregator-safety-net invariant from the skill-routing
capability spec (ASR-degraded and picker-failure paths fall through to
the aggregator and must still reach this skill's tools).
```

**Why panic, not a `Result`:** this is a boot-time wiring error, not a runtime condition. The orchestrator should refuse to start with a misconfigured registry, the same way it would refuse to start without an ASR URL.

### 4. The registry replaces the three current sites

`server.rs` ends up with one builder call. The fallthrough is constructed AFTER the registry (it consumes the registry's aggregator-ordered view), so it lives in the `SkillRouter`'s fallthrough slot rather than inside the registry — see Decision 5 for why.

```rust
let registry = SkillRegistry::builder()
    .skill(Box::new(NowPlayingSkill::new()))
    .skill(Box::new(PlaybackControlSkill::new()))
    .skill(Box::new(BbcSkill::new()))
    .skill(Box::new(SpotifySkill::new(spotify_client.clone(), current_provider.clone())))
    .skill(Box::new(StopEverythingSkill::new()))
    .skill(Box::new(TimerSkill::new()))
    .skill(Box::new(ShoppingListSkill::new()))
    .skill(Box::new(WeatherSkill::new()))
    .skill(Box::new(MathsSkill::new()))
    .build(); // panics on invariant violation

let llm_aggregate = LlmAggregate::from_registry(&registry);
let fallthrough = LlmFallthroughSkill::new(llm_aggregate);
let fallthrough_id = fallthrough.id();

let mut router = SkillRouter::from_registry(registry, Box::new(fallthrough));
if config.skill_picker_enabled {
    router = router.with_picker_from_registry(picker_cfg);
}
```

The registry exposes the three derived views internally:

- `dispatch_list()` — toposorted by `before`, used by `SkillRouter::from_registry` (which consumes the registry and takes ownership of the dispatch list).
- `picker_advertised_ids()` — subset where `picker_advertised: true`. Consumed indirectly: `with_picker_from_registry` reads `manifest().picker_advertised` from the router's own copy of the dispatch list (the registry has already been consumed by that point).
- `aggregator_skills_in_order()` — subset with `aggregator_order: Some(_)`, sorted by that position. `LlmAggregate::from_registry(&registry)` reads each skill's `system_prompt_fragment` + `tool_subset` through this view to build the aggregator prompt + tool union.

**Aggregator order is preserved explicitly:** the existing `build_llm_aggregate()` order is not the same as dispatch order. `aggregator_order: Option<u32>` lives on the manifest — `Some(n)` means "include at position n"; `None` means "not in the aggregator." This collapses `aggregator_advertised: bool` into the order field. The invariant check becomes `picker_advertised && aggregator_order.is_none()` is forbidden.

### 5. `LlmFallthroughSkill` is constructed from the registry, not from a separate list

Today `build_llm_aggregate()` instantiates fresh skill copies and asks each for its prompt fragment + tool subset. With the registry it becomes:

```rust
let aggregate = LlmAggregate::from_registry(&registry);
let fallthrough = LlmFallthroughSkill::new(aggregate);
```

The fallthrough is then handed to `SkillRouter::from_registry(registry, Box::new(fallthrough))`, which consumes the registry and pairs the dispatch list with the fallthrough.

**Why the fallthrough is NOT a `.fallthrough(...)` slot on the registry builder:** the fallthrough's `LlmAggregate` is built FROM the registry's `aggregator_skills_in_order()` view. That creates a chicken-and-egg: you can't pass the fallthrough into the builder without first building the registry. The cleanest fix is to keep the registry focused on the regular skills, and let the router (which already had a fallthrough slot) own the fallthrough — produced via a two-step `LlmAggregate::from_registry → LlmFallthroughSkill::new`.

The "dummy SpotifyClient for prompt assembly" workaround (skills/mod.rs:75-77) goes away — the real SpotifySkill instance in the registry contributes its `system_prompt_fragment` and `tool_subset`, which are static and don't touch the client.

## Risks / Trade-offs

- **[Risk] Snapshot test failure from order drift.** → Mitigation: the `aggregator_order` field on the manifest is set explicitly per skill to match the current order; the snapshot test is the safety net. The task list includes "run snapshot test, do not update baseline" as an acceptance check.

- **[Risk] Topological sort produces a different dispatch order than today.** → Mitigation: a new test pins the dispatch order exactly to today's: `NowPlaying → PlaybackControl → Bbc → Spotify → StopEverything → Timer → ShoppingList → Weather → Maths`. The `before` declarations are chosen to produce this exact order under stable tiebreaking (registration order).

- **[Risk] A skill author forgets to set `manifest()`.** → Mitigation: no default impl on the trait — `manifest()` is required. Compile error if omitted.

- **[Trade-off] The manifest lives in `radiobox-voice`, but `before: &[&str]` references concrete skill ids that only exist in `radiobox-orchestrator`.** That's fine: the trait method returns the manifest, but `before` is just data, not a typed reference. The registry validates the references at `build()` time.

- **[Trade-off] Adding a new aggregator-included skill requires picking an `aggregator_order` number.** This is one extra decision per skill, but it's explicit instead of "wherever I happen to put the `Box::new` call in `build_llm_aggregate()`." Acceptable.

## Migration Plan

Pure refactor — no runtime behaviour change. Land in one PR:

1. Add `SkillManifest` + `manifest()` requirement on the trait.
2. Add `manifest()` impl to every existing skill.
3. Add `SkillRegistry` to `radiobox-orchestrator/src/skills/`.
4. Replace the three registration blocks in `server.rs` with `SkillRegistry::builder()`.
5. `LlmFallthroughSkill::new` is fed from the registry's aggregator view.
6. Drop the unused `for_prompt_assembly` `SpotifyClient` constructor.

No deployment / config change. Rollback = revert the PR.

## Open Questions

- Should the manifest also declare picker `description` (the human-readable hint) so the description lives alongside the routing properties? Currently `Skill::description()` is a separate trait method that defaults to `id()`. Probably leave it as-is — orthogonal concern, expansion can come later if needed.
