# skill-routing Specification

## Purpose
TBD - created by archiving change skill-claim-router-weather-spike. Update Purpose after archive.
## Requirements
### Requirement: Two-phase skill contract — claim and dispatch

A skill SHALL expose two capabilities to the router: a `claim` phase that decides cheaply whether the skill wants to handle an utterance, and a `dispatch` phase that produces the outcome. The claim phase MUST NOT call an LLM, MUST NOT perform network I/O, and MUST be deterministic with respect to the utterance and the skill's static configuration. A skill MAY claim and then fail to dispatch (returning a `SkillFailure`); claiming is "this is mine" not "I will succeed."

The router SHALL walk registered skills in registration order and call `claim` on each. The first skill that returns a non-empty claim wins the turn; the router then calls that skill's `dispatch` with the claim payload. Existing skills SHALL retain their current behaviour through a default `claim` implementation that wraps their existing dispatch logic so a regex match equates to a positive claim.

#### Scenario: Cheap claim is exercised before any LLM call

- **WHEN** the router routes an utterance and a registered skill returns a non-empty claim
- **THEN** no LLM call is issued
- **AND** that skill's `dispatch` is the only handler invoked for the turn

#### Scenario: Claim does not commit to success

- **WHEN** a skill claims an utterance but its `dispatch` returns a `SkillFailure` (e.g. resolver unavailable)
- **THEN** the turn ends with that `SkillFailure` attributed to the claiming skill
- **AND** the router does NOT retry by walking remaining skills or invoking the skill-picker

#### Scenario: Default claim preserves today's behaviour for unmigrated skills

- **WHEN** a skill has not been migrated to the new two-phase contract and uses the default `claim` impl
- **THEN** the skill's outward behaviour through the router is identical to its pre-change behaviour (same outcomes for the same utterances)

#### Scenario: Claim is bounded in cost

- **WHEN** the skill-routing eval corpus is run with timing instrumentation
- **THEN** mean `claim` wall-clock per skill per utterance is under 5 milliseconds

### Requirement: Skill-picker LLM router selects a skill on no-claim

When no registered skill claims an utterance, the router SHALL invoke a skill-picker LLM call. The skill-picker prompt SHALL contain the registered skills' identifiers and one-line descriptions only — it SHALL NOT contain skill-specific tool schemas, parameter lists, or prompt fragments. The skill-picker SHALL emit a single skill identifier from the offered set; the chosen skill's `dispatch` then runs.

If the skill-picker emits a value not in the offered identifier set, the router SHALL treat the response as invalid and fall through to the aggregator skill. The orchestrator SHALL record the invalid-response event in its diagnostics.

#### Scenario: Skill-picker selects weather for weather-shaped utterance

- **WHEN** the user utters "what's the weather in Zurich" and no regex-claiming skill claims
- **THEN** the skill-picker LLM is invoked
- **AND** the picker emits the weather skill's identifier
- **AND** the weather skill's `dispatch` produces a `weather_query` outcome

#### Scenario: Skill-picker prompt excludes tool schemas

- **WHEN** the skill-picker prompt is rendered
- **THEN** it contains the identifier and one-line description of each registered skill
- **AND** it does NOT contain any JSON schema, parameter list, or per-skill prompt fragment from any skill

#### Scenario: Invalid picker response falls through to aggregator

- **WHEN** the skill-picker emits a token that is not in the offered identifier set
- **THEN** the router invokes the aggregator skill's `dispatch` (today's `LlmFallthroughSkill`)
- **AND** the turn's diagnostics record `picker_invalid_response`

### Requirement: A claimed or picker-selected skill MAY own its LLM call

A skill that wins a turn through claim OR through picker selection MAY make its own LLM call as part of its `dispatch`. When it does so, the LLM call SHALL use a system prompt and tool list scoped to that skill only — no other skill's prompt fragment, no other skill's tool schema. The skill SHALL use the same chat surface and model as the aggregator (no second resident model).

#### Scenario: Scoped skill call uses only its own tools

- **WHEN** the weather skill makes its scoped LLM call as part of `dispatch`
- **THEN** the tool list sent to the model contains exactly `weather_query`
- **AND** the system prompt contains only the weather skill's prompt fragment plus cross-skill prelude rules (heard_text contract, wake-phrase rule)

#### Scenario: Scoped skill call reuses the warm model

- **WHEN** any skill's scoped LLM call is issued
- **THEN** it targets the same Ollama base URL and model identifier as the aggregator
- **AND** no additional model is loaded as a resident in the Ollama instance

### Requirement: Per-turn routing path is observable

Every turn handled by the router SHALL record a `route_path` diagnostic taking one of three values: `claimed` (a skill's claim handler matched and no LLM picker was invoked), `picker_routed` (no skill claimed and the picker selected a skill that owns its own LLM call), or `aggregator_fallthrough` (the picker either selected the aggregator skill explicitly or emitted an invalid response and the aggregator handled the turn). When `route_path = picker_routed`, the diagnostic SHALL additionally record the picker's selected skill identifier.

#### Scenario: Claimed path is attributed

- **WHEN** `playback_control`'s regex claim matches "pause"
- **THEN** the turn's activations record has `route_path = claimed`

#### Scenario: Picker-routed path is attributed with the pick

- **WHEN** "what's the weather" is picker-routed to the weather skill
- **THEN** the turn's activations record has `route_path = picker_routed`
- **AND** the record's `picker_pick` field equals the weather skill's identifier

#### Scenario: Aggregator-fallthrough path is attributed

- **WHEN** an utterance is not claimed and the picker selects the aggregator (or returns an invalid response)
- **THEN** the turn's activations record has `route_path = aggregator_fallthrough`

### Requirement: Eval-gated rollout via runtime flag

The orchestrator SHALL expose a runtime flag controlling whether the skill-picker path is active. With the flag off, the router SHALL exhibit pre-change behaviour: walk registered skills, then invoke the aggregator on no-claim, with no skill-picker LLM call. With the flag on, the router SHALL exhibit new behaviour: walk registered skills' claim phase, then invoke the skill-picker on no-claim. The flag SHALL be readable at orchestrator boot and SHALL NOT be evaluated per request.

#### Scenario: Flag off preserves baseline behaviour

- **WHEN** the orchestrator boots with the skill-picker flag disabled
- **THEN** no skill-picker LLM call is ever invoked
- **AND** the routing topology is identical to the pre-change behaviour

#### Scenario: Flag on enables claim-then-picker routing

- **WHEN** the orchestrator boots with the skill-picker flag enabled
- **THEN** unclaimed utterances trigger a skill-picker LLM call before any aggregator call

