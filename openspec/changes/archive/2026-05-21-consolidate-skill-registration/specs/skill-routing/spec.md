## ADDED Requirements

### Requirement: Each skill declares its routing properties via a SkillManifest

Every `Skill` impl in the orchestrator SHALL provide a `manifest()` method returning a `&'static SkillManifest` that declares:

- `claims_via_regex: bool` — whether the skill's `claim` is a cheap regex/keyword probe that can return `Some` before any LLM call.
- `picker_advertised: bool` — whether the skill's id is offered to the picker LLM as a routable option.
- `aggregator_order: Option<u32>` — `Some(n)` to include the skill's `system_prompt_fragment` and `tool_subset` in the aggregator's union at position `n`; `None` to exclude.
- `before: &'static [&'static str]` — skill ids this skill MUST be registered before, used to derive claim-phase iteration order.

The orchestrator SHALL construct exactly one `SkillRegistry` at boot from the list of registered skills. The registry SHALL derive the three operational views (claim-phase dispatch list, picker advertised set, aggregator skill set) from the manifests — they are not declared separately.

#### Scenario: A skill's manifest determines all three of its routing properties

- **WHEN** a skill `FooSkill` is registered with `manifest = { claims_via_regex: false, picker_advertised: true, aggregator_order: Some(50), before: &[] }`
- **THEN** `FooSkill` does NOT appear in the claim-phase short-circuit (its `claim` is never given precedence)
- **AND** `FooSkill`'s id appears in the picker's option set
- **AND** `FooSkill`'s `system_prompt_fragment` and `tool_subset` appear in the aggregator at position 50

#### Scenario: A skill's `before` declarations determine claim precedence

- **WHEN** `PlaybackControlSkill` is registered with `before: &["bbc", "spotify"]`
- **AND** the registry produces the dispatch list via topological sort with registration-order tiebreaking
- **THEN** `PlaybackControlSkill` appears in the dispatch list before both `BbcSkill` and `SpotifySkill`
- **AND** the existing claim-precedence scenarios (`"play it again"` routes to PlaybackControl, not Spotify; `"play that BBC track"` routes to BBC, not Spotify) continue to pass byte-for-byte

#### Scenario: An unknown `before` reference fails at registry construction

- **WHEN** a skill is registered with `before: &["does-not-exist"]`
- **AND** the registry is built
- **THEN** construction panics with a message naming the unknown id

### Requirement: The aggregator-safety-net invariant is enforced at registry construction

The orchestrator SHALL refuse to start if any registered skill has `picker_advertised: true` and `aggregator_order: None`. This makes the safety-net rule from the existing Spotify scenario ("Aggregator tool union includes play_spotify" — applied generally) structural rather than conventional.

The rationale, repeated here so it survives changes to the implementation: the picker is an overlay on the aggregator. ASR-degraded turns, picker-invalid-response turns, and the `gemma_text` test-fallback path all fall through to the aggregator. If a skill is picker-advertised but missing from the aggregator, those fall-through paths cannot reach its tools — a silent routing failure rather than a loud one.

#### Scenario: A picker-advertised skill missing from the aggregator panics at boot

- **WHEN** `WeatherSkill` is registered with `manifest = { picker_advertised: true, aggregator_order: None, ... }`
- **AND** the orchestrator attempts to build the `SkillRegistry`
- **THEN** construction panics with a message naming `weather` and the invariant
- **AND** the orchestrator process does not begin serving HTTP

#### Scenario: A picker-advertised skill with an aggregator slot validates cleanly

- **WHEN** every picker-advertised skill in the registered list has `aggregator_order: Some(_)`
- **THEN** registry construction succeeds
- **AND** the orchestrator begins serving HTTP

### Requirement: Skill registration happens in exactly one site

The orchestrator SHALL register all skills via a single call (`SkillRegistry::builder()...build()`) in `crates/radiobox-orchestrator/src/server.rs`. The previous three sites (the main `skill_list`, the picker `scoped_skills` set, and `build_llm_aggregate()`) SHALL be removed; their behaviour SHALL be derived from the registry.

This requirement is testable as a structural invariant: a grep for `Box::new(WeatherSkill::new())` (or any other skill constructor) across the orchestrator crate SHALL return at most one match outside of tests.

#### Scenario: Adding a new skill requires editing exactly one file in production code

- **WHEN** a developer adds a new `FooSkill` to the orchestrator
- **AND** the skill is intended to be picker-advertised and aggregator-included
- **THEN** the developer creates `crates/radiobox-orchestrator/src/skills/foo.rs` with the skill impl and its `manifest()`
- **AND** the developer adds one line `.skill(Box::new(FooSkill::new()))` to the registry builder in `server.rs`
- **AND** no edit to a picker list or an aggregator list is required — the registry derives both from the manifest

#### Scenario: Each existing skill constructor is referenced once outside tests

- **WHEN** the orchestrator source under `crates/radiobox-orchestrator/src/` is searched for skill-constructor calls (outside `#[cfg(test)]` modules and the `tests/` directory)
- **THEN** `NowPlayingSkill::new`, `PlaybackControlSkill::new`, `BbcSkill::new`, `SpotifySkill::new`, `StopEverythingSkill::new`, `TimerSkill::new`, `ShoppingListSkill::new`, `WeatherSkill::new`, and `MathsSkill::new` each appear exactly once

### Requirement: Existing dispatch order, picker set, and aggregator order are preserved

The migration to manifests SHALL be behaviour-preserving. The derived dispatch list, picker advertised set, and aggregator order SHALL match today's values byte-for-byte:

- **Dispatch order**: `NowPlaying → PlaybackControl → Bbc → Spotify → StopEverything → Timer → ShoppingList → Weather → Maths`.
- **Picker advertised set**: `weather`, `bbc`, `timer`, `shopping-list`, `maths` (plus the aggregator fallthrough id).
- **Aggregator order**: `Bbc → PlaybackControl → NowPlaying → ShoppingList → Timer → StopEverything → Weather → Spotify → Maths`.

The aggregator order is pinned by `registry_aggregator_order_matches_pre_change` (in `skills/assembly_snapshot_tests.rs`), which builds a registry from the real skill manifests and asserts the resulting aggregator-ordered ids equal `["bbc", "playback-control", "now-playing", "shopping-list", "timer", "stop-everything", "weather", "spotify", "maths"]`. The companion `per_skill_tool_ownership_is_exclusive` test (also against the registry-built aggregate) catches accidental tool double-registration.

(An earlier slice's snapshot test `assembled_prompt_matches_pre_s25_baseline` was deleted in the `per-skill-prompt-and-schema-diet` change; references to it elsewhere in this design are historical.)

#### Scenario: Aggregator order is preserved

- **WHEN** the orchestrator boots with the manifest-based registry
- **AND** `LlmAggregate::from_registry` assembles the system prompt and tool union
- **THEN** the aggregator-ordered skill ids equal `bbc, playback-control, now-playing, shopping-list, timer, stop-everything, weather, spotify, maths`
- **AND** `registry_aggregator_order_matches_pre_change` passes
- **AND** `per_skill_tool_ownership_is_exclusive` passes

#### Scenario: Dispatch order matches today's claim-precedence order

- **WHEN** the orchestrator boots
- **AND** the registry's dispatch list is inspected
- **THEN** the order is `NowPlaying, PlaybackControl, Bbc, Spotify, StopEverything, Timer, ShoppingList, Weather, Maths`
- **AND** all `skill-routing` precedence scenarios from the existing spec continue to pass
