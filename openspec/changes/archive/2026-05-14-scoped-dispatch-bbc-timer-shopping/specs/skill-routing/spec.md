## ADDED Requirements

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
