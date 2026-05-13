## ADDED Requirements

### Requirement: LLM intent prompt and tool list are assembled from per-skill registrations

The orchestrator SHALL construct the system prompt and tool list sent to the intent LLM by concatenating per-skill prompt fragments and unioning per-skill tool subsets registered through the skills router, rather than reading them from a single global constant or function. This requirement exists to document and enforce the structural contract introduced by roadmap slice S2.5 — the prerequisite for the prompt diet (S3) and for any future per-skill LLM call.

The assembly is behaviour-neutral with respect to the model: the assembled system prompt SHALL be byte-equivalent to the pre-S2.5 monolithic `SYSTEM_PROMPT` constant, and the assembled tool list SHALL be set-equivalent (sorted by tool name) to the pre-S2.5 monolithic `tool_definitions()` output. Snapshot tests against captured pre-S2.5 baselines are the regression gate.

The shared header (preamble + `heard_text` contract) MAY remain in the aggregator since it is genuinely cross-skill. All per-tool rules SHALL live in the skill that owns the corresponding tool.

#### Scenario: Assembled system prompt matches pre-S2.5 baseline

- **WHEN** the orchestrator boots and the `LlmFallthroughSkill` aggregator is constructed from the registered skill list
- **THEN** the aggregator's assembled system prompt is byte-equivalent to the captured `system_prompt_pre_s25.txt` snapshot

#### Scenario: Assembled tool list matches pre-S2.5 baseline

- **WHEN** the orchestrator boots and the `LlmFallthroughSkill` aggregator is constructed from the registered skill list
- **THEN** the aggregator's assembled tool list, sorted by tool name, is JSON-equivalent to the captured `tool_definitions_pre_s25.json` snapshot

#### Scenario: Per-skill tool ownership is exclusive

- **WHEN** the aggregator collects tool subsets from every registered skill
- **THEN** each tool name in the assembled list is contributed by exactly one skill (no duplicates, no orphan globals)

#### Scenario: Global SYSTEM_PROMPT and tool_definitions are removed

- **WHEN** the codebase is searched after slice S2.5 lands
- **THEN** there is no module-level `SYSTEM_PROMPT` constant in `radiobox-voice` and no `tool_definitions()` function in `radiobox-common` that returns the union of all tool schemas

#### Scenario: Eval corpus accuracy is unchanged

- **WHEN** the existing 50-utterance eval corpus is run against the post-S2.5 orchestrator
- **THEN** the pass/fail counts match the pre-S2.5 baseline recorded on `main` immediately before the change landed
