## MODIFIED Requirements

### Requirement: LLM intent prompt and tool list are assembled from per-skill registrations

The orchestrator SHALL construct the system prompt and tool list sent to the *aggregator* intent LLM call by concatenating per-skill prompt fragments and unioning per-skill tool subsets registered through the skills router, rather than reading them from a single global constant or function. This requirement documents the structural contract introduced by roadmap slice S2.5 and refined by S3 — per-skill ownership of prompt fragments and tool subsets is the prerequisite for the prompt diet and for per-skill scoped LLM calls.

Slice "skill-claim-router-weather-spike" added a second path: a skill that is selected via the skill-picker (or that claims directly) MAY make its own LLM call with a system prompt and tool list scoped to that skill alone. When a skill takes that path, the aggregator's assembled prompt and tool list are NOT sent to the model for that turn. The skill-picker LLM call itself sees neither the aggregator prompt nor any tool schemas; it sees only skill identifiers and one-line descriptions (see the `skill-routing` capability).

Slice "scoped-dispatch-bbc-timer-shopping" extends scoped dispatch from one skill (weather) to four (weather, bbc, timer, shopping_list). The scoped-prompt-construction discipline introduced by weather SHALL apply uniformly across all picker-advertised skills: a scoped prompt is the skill's own `system_prompt_fragment` plus the universal preamble (`heard_text` contract + wake-phrase rule). Cross-skill rules (bare-verb disambiguation, "timer keyword required for *_timer tools", refuse-on-out-of-scope) SHALL NOT appear in scoped prompts — they live in the aggregator's `SHARED_FOOTER` and are read only on the aggregator-fallthrough path. See the `skill-routing` capability's "Scoped skill prompts omit cross-skill disambiguation rules" requirement for the testable contract.

The aggregator's prompt and tool union SHALL include the prompt fragments and tool subsets of every picker-advertised skill, regardless of whether those skills also ship scoped dispatch. This is the audio-only / picker-failure safety net (see `skill-routing` capability's "Aggregator tool union includes every picker-advertised skill's tools" requirement).

The shared header (preamble + `heard_text` contract + wake-phrase rule) MAY remain in the aggregator and MAY also be embedded in a skill's scoped prompt where the skill judges it relevant. Per-tool rules SHALL live in the skill that owns the corresponding tool.

#### Scenario: Aggregator assembly remains per-skill registered

- **WHEN** the orchestrator boots and the aggregator skill is constructed from the registered skill list
- **THEN** the aggregator's system prompt is the concatenation of registered skills' prompt fragments (in registration order)
- **AND** the aggregator's tool list is the union of registered skills' tool subsets

#### Scenario: A scoped skill call does not invoke the aggregator assembly

- **WHEN** a skill (e.g. weather, bbc, timer, shopping_list) handles a turn through its own scoped LLM call
- **THEN** no LLM call is issued using the aggregator's assembled prompt or tool list for that turn

#### Scenario: Scoped skill tool list is a subset of the registered union

- **WHEN** any skill makes its scoped LLM call
- **THEN** the tool list sent to the model is a subset of the registered tools whose owning skill is that skill
- **AND** it contains no tool registered under a different skill

#### Scenario: Per-skill tool ownership is exclusive

- **WHEN** the aggregator collects tool subsets from every registered skill
- **THEN** each tool name in the assembled list is contributed by exactly one skill (no duplicates, no orphan globals)

#### Scenario: Global SYSTEM_PROMPT and tool_definitions remain absent

- **WHEN** the codebase is searched after this slice lands
- **THEN** there is no module-level `SYSTEM_PROMPT` constant in `radiobox-voice` and no `tool_definitions()` function in `radiobox-common` that returns the union of all tool schemas

#### Scenario: Every picker-advertised skill has both a scoped prompt and an aggregator registration

- **WHEN** the orchestrator boots and the picker-advertised set is `[weather, bbc, timer, shopping_list]`
- **THEN** each of those skills owns a non-empty `<SKILL>_SCOPED_SYSTEM_PROMPT` constant containing only that skill's per-skill fragment plus the universal preamble
- **AND** each of those skills' `system_prompt_fragment()` is included in the aggregator's assembled system prompt
- **AND** each of those skills' `tool_subset()` is included in the aggregator's assembled tool union
