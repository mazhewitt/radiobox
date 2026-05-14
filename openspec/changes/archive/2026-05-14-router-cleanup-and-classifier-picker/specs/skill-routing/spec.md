## MODIFIED Requirements

### Requirement: Skill-picker LLM router selects a skill on no-claim

When no registered skill claims an utterance, the router SHALL invoke a skill-picker. The skill-picker SHALL emit a single skill identifier from the offered set; the chosen skill's `dispatch` then runs. The skill-picker's input SHALL be the registered skills' identifiers and one-line descriptions only — it SHALL NOT contain skill-specific tool schemas, parameter lists, or prompt fragments.

The skill-picker MAY be implemented as an LLM call, a learned classifier (e.g. TF-IDF + logistic regression, or an embedding + KNN model), or a hybrid that uses a classifier first and defers to an LLM when classifier confidence is below a configured threshold. The picker mechanism is an implementation detail of the router; the contract it satisfies (one offered identifier in, one identifier out) is the same regardless of mechanism.

If the skill-picker emits a value not in the offered identifier set, the router SHALL treat the response as invalid and fall through to the aggregator skill. The orchestrator SHALL record the invalid-response event in its diagnostics.

#### Scenario: Skill-picker selects weather for weather-shaped utterance

- **WHEN** the user utters "what's the weather in Zurich" and no regex-claiming skill claims
- **THEN** the skill-picker is invoked
- **AND** the picker emits the weather skill's identifier
- **AND** the weather skill's `dispatch` produces a `weather_query` outcome

#### Scenario: Skill-picker input excludes tool schemas

- **WHEN** the skill-picker is invoked
- **THEN** its input contains the identifier and one-line description of each registered skill
- **AND** it does NOT contain any JSON schema, parameter list, or per-skill prompt fragment from any skill

#### Scenario: Invalid picker response falls through to aggregator

- **WHEN** the skill-picker emits a token that is not in the offered identifier set
- **THEN** the router invokes the aggregator skill's `dispatch` (today's `LlmFallthroughSkill`)
- **AND** the turn's diagnostics record `picker_invalid_response`

#### Scenario: Picker mechanism is configurable per host

- **WHEN** the orchestrator boots with `RADIOBOX_SKILL_PICKER_KIND=llm`
- **THEN** every picker invocation uses the LLM call mechanism
- **WHEN** the orchestrator boots with `RADIOBOX_SKILL_PICKER_KIND=classifier`
- **THEN** every picker invocation uses the classifier mechanism with no LLM fallback
- **WHEN** the orchestrator boots with `RADIOBOX_SKILL_PICKER_KIND=hybrid` (the default)
- **THEN** every picker invocation runs the classifier first and only invokes the LLM mechanism when classifier confidence is below the configured threshold

## ADDED Requirements

### Requirement: Hybrid picker falls back to LLM on low classifier confidence

When the picker mechanism is `hybrid`, the router SHALL invoke the classifier first. If the classifier's confidence for its top prediction is greater than or equal to the configured threshold, the router SHALL use the classifier's prediction without invoking the LLM. If the classifier's confidence is below the threshold, the router SHALL invoke the LLM picker as a fallback and use its result.

The hybrid fallback preserves the LLM picker's robustness on novel phrasings the classifier may not have seen, while paying only the classifier inference cost (target <50 ms p95) on the common path. The confidence threshold SHALL be a runtime configuration knob, defaulted from the matrix-tuned value.

#### Scenario: High-confidence classifier pick is used directly

- **WHEN** the classifier returns its top prediction `bbc` with confidence 0.92 and the configured threshold is 0.7
- **THEN** the router uses `bbc` as the picker pick
- **AND** the router does NOT invoke the LLM picker for this turn
- **AND** the turn's diagnostics record `picker_kind = classifier`

#### Scenario: Low-confidence classifier defers to LLM

- **WHEN** the classifier returns its top prediction with confidence 0.45 and the configured threshold is 0.7
- **THEN** the router invokes the LLM picker as a fallback
- **AND** the router uses the LLM picker's result as the pick
- **AND** the turn's diagnostics record `picker_kind = classifier_fallback_llm`

### Requirement: Per-turn picker mechanism is observable

In addition to the existing `route_path` and `picker_pick` diagnostics, every turn that goes through the picker SHALL record the picker mechanism that produced the pick. The diagnostic field `picker_kind` SHALL take one of three values: `llm` (LLM picker invoked), `classifier` (classifier produced a high-confidence pick), or `classifier_fallback_llm` (classifier confidence below threshold, LLM picker invoked as fallback).

Claim-routed and aggregator-fallthrough turns SHALL emit `picker_kind = null` (or omit the field) since no picker was invoked. The `picker_kind` diagnostic is independent of the `route_path` diagnostic — a `route_path = picker_routed` turn always has a non-null `picker_kind`.

#### Scenario: Classifier-only pick is recorded

- **WHEN** an utterance is picker-routed via the classifier mechanism alone
- **THEN** the turn's activations record has `route_path = picker_routed`
- **AND** the record's `picker_kind` field equals `classifier`

#### Scenario: Classifier-then-LLM-fallback pick is recorded

- **WHEN** an utterance is picker-routed via the classifier mechanism with LLM fallback
- **THEN** the turn's activations record has `route_path = picker_routed`
- **AND** the record's `picker_kind` field equals `classifier_fallback_llm`

#### Scenario: Pure LLM pick is recorded

- **WHEN** the orchestrator boots with `RADIOBOX_SKILL_PICKER_KIND=llm` and an utterance is picker-routed
- **THEN** the turn's activations record has `route_path = picker_routed`
- **AND** the record's `picker_kind` field equals `llm`

#### Scenario: Claim path has no picker_kind

- **WHEN** an utterance is regex-claimed by `playback_control`
- **THEN** the turn's activations record has `route_path = claimed`
- **AND** the record's `picker_kind` field is null or absent

### Requirement: Claim payload may carry a pre-resolved command

The `Claim` type returned by `Skill::claim` SHALL provide an optional `stored_resolved: Option<ResolvedCommand>` field that a claim implementation MAY populate when its cheap probe (regex match, lookup, etc.) has already resolved the command. When this field is populated, the skill's `dispatch` SHALL consume the stored resolved command via `claim.stored_resolved.take()` and SHALL NOT re-run the resolution work. Claim implementations that do not resolve a command (e.g. a skill with no regex path, such as the weather skill before scoped dispatch) MAY leave the field as `None`.

The existing `stored_result: Option<Result<SkillOutcome, SkillFailure>>` field SHALL remain to support unmigrated skills that rely on the default `claim` impl wrapping `try_dispatch`. The two fields are independent: `stored_resolved` carries a pre-resolved command that `dispatch` will execute, `stored_result` carries an already-executed outcome that `dispatch` returns verbatim.

#### Scenario: Migrated skill caches resolved command on claim

- **WHEN** `BbcSkill::claim` matches a live-station phrase ("play Radio 4") via its regex
- **THEN** the returned `Claim` has `stored_resolved = Some(ResolvedPlayable::LiveStation("bbc_radio_fourfm"))`
- **AND** the skill's `dispatch` dispatches the live-station command without re-running the regex

#### Scenario: Skill with no resolution path leaves stored_resolved empty

- **WHEN** `WeatherSkill::claim` runs (weather has no regex)
- **THEN** the returned `Claim` (if any) has `stored_resolved = None`
- **AND** `WeatherSkill::dispatch` proceeds to issue its scoped LLM call as today
