## MODIFIED Requirements

### Requirement: Graceful handling of unresolvable utterances

When the system cannot map an utterance to a supported tool or skill, or can pick a tool but cannot resolve its entity against known mappings, it SHALL surface a clear, distinguishable error rather than silently succeed, invent an entity, or execute a default.

This requirement covers utterances that fall through every registered skill — including `WeatherSkill`, `TimerSkill`, `PlaybackControlSkill`, `StopEverythingSkill`, `NowPlayingSkill`, `ShoppingListSkill`, and the `BbcSkill` LLM fallthrough — and for which no skill produces a tool call. The canonical example of an unresolvable utterance is no longer `"what's the weather"` (which now resolves to the weather skill — see the `weather-forecast` capability) but rather an utterance that has no skill at all, such as `"What's the meaning of life"` or `"Tell me a joke"`.

#### Scenario: No tool matches the utterance

- **WHEN** the user utters something outside the supported skill surface (e.g. "What's the meaning of life")
- **THEN** the system exits non-zero with an error message indicating the utterance was not understood as a Radiobox command, including the `heard_text` for debugging

#### Scenario: Tool identified but entity cannot be resolved

- **WHEN** the user utters "Play Station Xyzzy" and the model correctly picks `play_live_radio` with station `"Station Xyzzy"`
- **THEN** the system exits non-zero with an error indicating the station could not be resolved, including the unresolved name and the `heard_text`

#### Scenario: Weather utterance is no longer unresolvable

- **WHEN** the user utters "what's the weather tomorrow"
- **THEN** the system does NOT exit with the unresolvable-utterance error
- **AND** the weather skill claims the utterance per the `weather-forecast` capability
- **AND** the response envelope carries `tool: "weather_query"` and a spoken forecast
