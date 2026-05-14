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

### Requirement: Picker-advertised set contains only skills with their own scoped dispatch

The skill-picker prompt's option set SHALL contain only the identifiers of skills that ship their own scoped `dispatch` implementation (i.e. skills that override the default `dispatch` from the `Skill` trait). Skills relying on the default `dispatch` (which delegates back to `try_dispatch`) SHALL NOT appear in the picker prompt; their utterances reach those skills via the aggregator-fallthrough path instead.

This invariant exists because a picker pick that lands in a default-`dispatch` skill produces a `SkillFailure` ("claimed but no result") for every utterance — `try_dispatch` returns `None` on the very utterances the picker is routing to it (otherwise the skill would have claimed in the cheap claim phase). Historically (matrix run 2026-05-13, slice S3.5 first attempt) advertising every registered skill regressed non-weather corpus accuracy from 98.3% to 68.3%; this requirement codifies the constraint that prevented the regression on the re-run.

#### Scenario: Picker prompt contains only scoped-dispatch skills

- **WHEN** the orchestrator boots with the skill-picker flag enabled and the picker prompt is rendered
- **THEN** every skill identifier in the prompt's option set (other than the aggregator fallthrough id) corresponds to a skill that overrides the trait's default `dispatch`
- **AND** no skill whose `dispatch` falls back to the default (which calls `try_dispatch`) appears in the option set

#### Scenario: Adding a new scoped skill requires picker prompt inclusion

- **WHEN** a new skill is introduced that overrides `dispatch` to issue a scoped LLM call
- **THEN** the skill SHALL be added to the picker-advertised set so that picker-routable utterances reach it
- **AND** the aggregator SHALL also include the skill's `tool_subset` (per the aggregator-safety-net invariant below)

#### Scenario: Demoting a skill out of the picker requires removing its scoped dispatch

- **WHEN** a skill is removed from the picker-advertised set
- **THEN** either the skill's `dispatch` override SHALL be removed (so the default delegation to `try_dispatch` is restored)
- **OR** the skill SHALL retain its scoped dispatch but routing SHALL be reachable only via direct claim or via the aggregator-fallthrough demux

### Requirement: Aggregator tool union includes every picker-advertised skill's tools

The aggregator skill's tool list SHALL include the `tool_subset` of every skill that appears in the picker-advertised set, regardless of whether those skills also own a scoped `dispatch`. The aggregator's prompt SHALL similarly include those skills' `system_prompt_fragment` values.

The aggregator is the safety net for paths that bypass the picker: audio-only utterances (when ASR is unavailable, the orchestrator passes raw audio to the LLM; the picker prompt is text-only and sees empty `Utterance::text`), picker LLM transient failures (Ollama timeout returning `InvalidResponse`), and picker responses outside the offered identifier set. Without this invariant, a picker-routed skill's utterances dispatch nowhere on the fallback paths and the user gets a refusal or a silent failure.

#### Scenario: Aggregator retains every picker-routed skill's tool subset

- **WHEN** the orchestrator constructs the aggregator skill from the registered skill list
- **THEN** for every skill in the picker-advertised set, the aggregator's tool list contains all tools returned by that skill's `tool_subset`
- **AND** the aggregator's system prompt contains that skill's `system_prompt_fragment`

#### Scenario: Audio-only fallback dispatches a picker-advertised skill via the aggregator

- **WHEN** an utterance arrives with audio only (ASR unavailable, gemma-audio fallback) and `Utterance::text` is empty
- **AND** the picker LLM call is therefore invoked with an empty user message
- **AND** the picker returns an invalid response
- **THEN** the aggregator runs with its full assembled prompt and tool union
- **AND** the aggregator MAY dispatch a tool belonging to a picker-advertised skill (e.g. `weather_query`, `add_to_shopping_list`)
- **AND** the resulting `route_path` is `aggregator_fallthrough` with `picker_invalid_response = true`

#### Scenario: Removing a tool from the aggregator requires removing its skill from the picker

- **WHEN** an author wants to remove a tool from the aggregator's union (e.g. to slim the prompt)
- **THEN** the owning skill SHALL also be removed from the picker-advertised set in the same change
- **AND** the change description SHALL document that audio-only and picker-failure paths no longer reach that tool

### Requirement: Scoped skill prompts omit cross-skill disambiguation rules

A skill's scoped LLM call prompt SHALL contain only that skill's own per-skill prompt fragment plus universal preamble (the `heard_text` contract and the wake-phrase rule). It SHALL NOT contain bare-verb disambiguation rules that refer to tools belonging to other skills (e.g. "bare 'stop' is `playback_control`, not `cancel_timer`") because those rules describe choices the model is no longer being asked to make on the scoped path — the scoped tool list is too narrow for the cross-skill choice to arise.

This requirement complements the existing `speech-understanding` rule "per-tool rules SHALL live in the skill that owns the corresponding tool." It applies symmetrically: a scoped prompt SHALL NOT carry rules about tools it does not list. Examples are anchored in the skill's own tool surface (e.g. BBC's "play More or Less" / "play PM" few-shots) and remain in the scoped prompt because they describe how to parse this skill's own utterances, not cross-skill choices.

#### Scenario: Scoped prompt contains only its own per-skill fragment and universal preamble

- **WHEN** any picker-advertised skill (`weather`, `bbc`, `timer`, `shopping_list`) issues its scoped LLM call
- **THEN** the rendered system prompt contains exactly that skill's `system_prompt_fragment` plus the universal preamble (heard_text contract + wake-phrase rule)
- **AND** the prompt contains no rule referring to a tool belonging to a different skill (e.g. weather's scoped prompt does not mention `playback_control`, `start_timer`, `add_to_shopping_list`, etc.)

#### Scenario: Skill-specific anchors stay in the scoped prompt

- **WHEN** the BBC skill renders its scoped LLM call prompt
- **THEN** the few-shot anchors for `play_audio` (e.g. "play More or Less → play_audio(name='More or Less')", "play PM → play_audio(name='PM')") remain present
- **AND** these anchors are NOT removed by the cross-skill-rule exclusion (they describe BBC's own tool, not a cross-skill choice)

#### Scenario: Aggregator prompt continues to carry the cross-skill rules

- **WHEN** the aggregator's assembled system prompt is rendered
- **THEN** the cross-skill disambiguation rules (bare-stop / bare-pause / "timer keyword required") remain in the aggregator's `SHARED_FOOTER`
- **AND** the aggregator path is the only path that needs them, because it is the only path that sees the union of every skill's tools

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

