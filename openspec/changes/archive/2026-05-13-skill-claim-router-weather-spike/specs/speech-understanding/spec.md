## MODIFIED Requirements

### Requirement: LLM intent prompt and tool list are assembled from per-skill registrations

The orchestrator SHALL construct the system prompt and tool list sent to the *aggregator* intent LLM call by concatenating per-skill prompt fragments and unioning per-skill tool subsets registered through the skills router, rather than reading them from a single global constant or function. This requirement documents the structural contract introduced by roadmap slice S2.5 and refined by S3 — per-skill ownership of prompt fragments and tool subsets is the prerequisite for the prompt diet and for per-skill scoped LLM calls.

Slice "skill-claim-router-weather-spike" adds a second path: a skill that is selected via the skill-picker (or that claims directly) MAY make its own LLM call with a system prompt and tool list scoped to that skill alone. When a skill takes that path, the aggregator's assembled prompt and tool list are NOT sent to the model for that turn. The skill-picker LLM call itself sees neither the aggregator prompt nor any tool schemas; it sees only skill identifiers and one-line descriptions (see the `skill-routing` capability).

The shared header (preamble + `heard_text` contract + wake-phrase rule) MAY remain in the aggregator and MAY also be embedded in a skill's scoped prompt where the skill judges it relevant. Per-tool rules SHALL live in the skill that owns the corresponding tool.

#### Scenario: Aggregator assembly remains per-skill registered

- **WHEN** the orchestrator boots and the aggregator skill is constructed from the registered skill list
- **THEN** the aggregator's system prompt is the concatenation of registered skills' prompt fragments (in registration order)
- **AND** the aggregator's tool list is the union of registered skills' tool subsets

#### Scenario: A scoped skill call does not invoke the aggregator assembly

- **WHEN** a skill (e.g. weather) handles a turn through its own scoped LLM call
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
