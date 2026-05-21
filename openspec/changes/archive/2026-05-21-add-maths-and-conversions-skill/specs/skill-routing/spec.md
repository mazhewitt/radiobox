## ADDED Requirements

### Requirement: MathsSkill is picker-advertised with `claim=None`

The `MathsSkill` SHALL be advertised in the picker's option set (alongside `weather`, `bbc`, `playback-control`, `timer`, etc. — the existing advertised set). The skill's `claim` method SHALL return `None` for every utterance — there SHALL NOT be a closed-vocab regex fast path for maths. Routing for maths utterances SHALL therefore always traverse the picker phase rather than the Phase-1 claim loop.

The picker's prompt description for `maths` SHALL be `"quick arithmetic and unit conversions (calculate, convert)"` (or close equivalent). The picker corpus (`picker_aug.csv` or the equivalent loaded labelled corpus used by the TF-IDF / KNN classifier) SHALL include between 12 and 20 maths-labelled phrasings sourced from actual family vocabulary per [`feedback_picker_corpus_actual_family_phrasings`](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/feedback_picker_corpus_actual_family_phrasings.md). Synthetic synonyms beyond what the family has actually said SHALL NOT be added.

The picker-routed dispatch path for `maths` SHALL issue a scoped LLM call (or skip the LLM via the deterministic parser — see `maths-and-conversions` capability spec) using **only** `[calculate_schema(), convert_schema()]`. The aggregator's union of tools SHALL NOT leak into the scoped path.

#### Scenario: Picker advertises maths

- **WHEN** the orchestrator boots with `RADIOBOX_SKILL_PICKER=1` and the picker prompt is rendered
- **THEN** the rendered option set includes `maths` with its description
- **AND** the picker can route an utterance to `maths`

#### Scenario: MathsSkill never claims at the regex layer

- **WHEN** any utterance is presented to `MathsSkill::claim`
- **THEN** the claim returns `None`
- **AND** `route_path` for a maths-routed turn is recorded as `picker_routed`, never `claimed`

#### Scenario: Maths scoped dispatch carries only maths tools

- **WHEN** the picker selects `maths` and the router invokes `MathsSkill::dispatch`
- **AND** dispatch issues the Gemma fallback `ollama::chat` call
- **THEN** the request's `tools` array contains exactly `calculate` and `convert`
- **AND** no other tool name (e.g. `weather_query`, `play_live_radio`, `start_timer`) appears in the serialised tool list

### Requirement: BBC / Timer / Playback regex claims take precedence over picker maths routing

The `BbcSkill`, `TimerSkill`, `PlaybackControlSkill`, `StopEverythingSkill`, and `SpotifySkill` regex-claim paths SHALL run before the picker phase per the existing router ordering. An utterance that matches one of those regex claims SHALL NOT reach the picker, even if it superficially looks maths-like (e.g. `"set a timer for five minutes"` contains a number but is a timer claim).

This is already the router's contract; the requirement is restated here to make the maths-vs-timer disambiguation explicit and testable.

#### Scenario: Timer phrasing with a duration never routes to maths

- **WHEN** the user says `"set a timer for five minutes"`
- **THEN** `TimerSkill::claim` returns a non-empty claim
- **AND** the picker is never invoked
- **AND** `route_path` is `claimed`
- **AND** the activation record's `intent.skill` is `"timer"`

#### Scenario: Bare "stop" never routes to maths

- **WHEN** the user says `"stop"` while audio is playing
- **THEN** `PlaybackControlSkill::claim` returns a non-empty claim
- **AND** the picker is never invoked
- **AND** `intent.skill` is `"playback-control"`
