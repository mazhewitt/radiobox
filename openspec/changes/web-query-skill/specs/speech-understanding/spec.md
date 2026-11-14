## MODIFIED Requirements

### Requirement: Graceful handling of unresolvable utterances

When the system cannot map an utterance to a supported tool or skill, or can pick a tool but cannot resolve its entity against known mappings, it SHALL surface a clear, distinguishable error rather than silently succeed, invent an entity, or execute a default.

This requirement covers utterances that fall through every registered skill — including `WeatherSkill`, `TimerSkill`, `PlaybackControlSkill`, `StopEverythingSkill`, `NowPlayingSkill`, `ShoppingListSkill`, and the `BbcSkill` LLM fallthrough — and for which no skill produces a tool call. The canonical example of an unresolvable utterance is no longer `"what's the weather"` (which now resolves to the weather skill — see the `weather-forecast` capability) but rather an utterance that has no skill at all, such as `"Tell me a joke"`. Open factual or current-information questions (e.g. `"when does Migros close today"`) are no longer unresolvable: they route to the `web_query` skill (see the `web-query` capability).

#### Scenario: No tool matches the utterance

- **WHEN** the user utters something outside the supported skill surface (e.g. "Tell me a joke")
- **THEN** the system exits non-zero with an error message indicating the utterance was not understood as a Radiobox command, including the `heard_text` for debugging

#### Scenario: Tool identified but entity cannot be resolved

- **WHEN** the user utters "Play Station Xyzzy" and the model correctly picks `play_live_radio` with station `"Station Xyzzy"`
- **THEN** the system exits non-zero with an error indicating the station could not be resolved, including the unresolved name and the `heard_text`

#### Scenario: Weather utterance is no longer unresolvable

- **WHEN** the user utters "what's the weather tomorrow"
- **THEN** the system does NOT exit with the unresolvable-utterance error
- **AND** the weather skill claims the utterance per the `weather-forecast` capability
- **AND** the response envelope carries `tool: "weather_query"` and a spoken forecast

#### Scenario: Open factual question is no longer unresolvable

- **WHEN** the user utters "when does Migros close today"
- **THEN** the system does NOT exit with the unresolvable-utterance error
- **AND** the turn routes to `web_query` per the `web-query` capability, which speaks an answer or its honest failure reply

### Requirement: Confident wakeword no-route turns receive spoken feedback

When a `/listen` turn falls through every registered skill and the LLM aggregator produces no tool call (`NoToolCall`), the orchestrator SHALL decide whether to speak based on the request source and the wake confidence, rather than unconditionally suppressing it for `source=wakeword`.

The orchestrator SHALL speak a short capability-teaching line through the existing `speak_error()` Piper path (the canonical phrase is the no-route teaching backstop derived from the authored voice-help capability overview — "I can't do that. I can do radio and podcasts, music, timers, weather, shopping list, maths, lights and general questions. Ask me what I can do." — at most 30 words; exact wording MAY be tuned during implementation, but it SHALL be composed from the same authored category list the voice-help overview names, so the two spoken surfaces cannot drift, and no new canned asset SHALL be baked) in all of the following cases:

- the request `source` is not `wakeword` (e.g. CLI or push-to-talk), OR
- `wake_confidence` is absent (older satellite build, or a source that omits it), OR
- `wake_confidence` is present and `>= RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`.

The orchestrator SHALL stay silent (no spoken feedback) only when ALL of the following hold: `source == wakeword`, `wake_confidence` is present, and `wake_confidence < RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`. This preserves quietness on accidental low-confidence wakes.

The threshold SHALL be read from `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`, defaulting to `0.80`.

This requirement applies only to the no-tool-call ("did not pick any tool") fallthrough outcome. It SHALL NOT alter the `stripped_empty` wake-only short-circuit (which keeps its late-boop behaviour and never reaches this decision), the ASR-unreachable error TTS, or any path where a skill produced a tool call.

#### Scenario: Confident wakeword miss speaks an apology

- **WHEN** a `/listen` request arrives with `source=wakeword`, `wake_confidence=0.92`, the transcript has real words beyond the wake phrase, no closed-vocab skill claims it, and the aggregator returns no tool call
- **THEN** the orchestrator speaks the capability-teaching backstop ("I can't do that. I can do … Ask me what I can do.") via the Piper `speak_error` path
- **AND** the listen window duck is released

#### Scenario: Low-confidence wakeword miss stays silent

- **WHEN** a `/listen` request arrives with `source=wakeword`, `wake_confidence=0.55` (below the 0.80 default), and the aggregator returns no tool call
- **THEN** the orchestrator speaks nothing
- **AND** the listen window duck is released

#### Scenario: Missing wake_confidence fails open

- **WHEN** a `/listen` request arrives with `source=wakeword`, no `wake_confidence` field, and the aggregator returns no tool call
- **THEN** the orchestrator speaks the teaching backstop (fail-open)

#### Scenario: Non-wakeword source always speaks

- **WHEN** a `/listen` request arrives with `source=cli` (or any non-wakeword source) and the aggregator returns no tool call
- **THEN** the orchestrator speaks the teaching backstop regardless of any `wake_confidence` value

#### Scenario: Threshold is env-tunable

- **WHEN** `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` is set to `0.95` and a wakeword miss arrives with `wake_confidence=0.90`
- **THEN** the orchestrator stays silent (0.90 < 0.95)

#### Scenario: Tool-call turns are unaffected

- **WHEN** a `/listen` request resolves to a tool call (any skill produces an outcome)
- **THEN** this requirement does not apply and no teaching backstop is spoken on the success path

#### Scenario: The teaching line is derived from the authored capability overview

- **WHEN** the spoken no-route line is assembled
- **THEN** it is composed from the same authored capability-category list the voice-help overview names (one source of truth), and every category it speaks is also named by that overview
- **AND** it names no tool identifier, is at most 30 words, and ends with an invitation to ask what the system can do

#### Scenario: The two no-route outcomes stay distinguishable in logs

- **WHEN** a no-route turn is decided either way
- **THEN** the turn's `orch.recv` span carries an attribute distinguishing the spoken teaching response from the suppressed silent one
- **AND** the `outcome` and `route_path` span attributes are unchanged
