## Purpose

Voice help is the spoken teaching surface: "what can you do?" and "how do I…" questions get human-authored answers. The LLM only selects a `(topic, subtopic)` pair via the closed-enum `help` tool; everything spoken comes verbatim from authored content contributed per-skill through `Skill::help_fragment()` (see `radiobox_common::help_topics`). Trust model from the 2026-07 spike: trust Gemma to classify, never let it compose or recall help content.

## Requirements

### Requirement: Help questions get a spoken, human-authored answer

The orchestrator SHALL answer help questions ("what can you do?", "how do timers work?", "how do I set multiple timers?") by speaking human-authored help text. The LLM's role SHALL be limited to selecting a `(topic, subtopic)` pair via a `help` tool whose topic set is a closed enum; the spoken text SHALL always come verbatim from authored help content — never model-generated. The answer path SHALL make no resolver call and no second LLM call, and works with no VPN and no content tier.

#### Scenario: Topic + subtopic question gets the authored subtopic answer

- **WHEN** the user asks "how do I set multiple timers?"
- **THEN** the aggregator selects `help(topic: "timers", subtopic: "multiple")`
- **AND** the orchestrator speaks the authored `timers/multiple` text verbatim via the confirmation dispatch seam
- **AND** no resolver call and no additional LLM call is made

#### Scenario: Topic-only question gets the topic's basics answer

- **WHEN** the user asks "how do timers work?" and the model selects `help(topic: "timers")` with no subtopic
- **THEN** the orchestrator speaks the authored `timers` basics text

#### Scenario: Unknown or unmatched subtopic falls back to nearest subtopic

- **WHEN** the model selects `help` with a valid topic but a subtopic that does not match any authored doc
- **THEN** the orchestrator speaks the topic's basics text (nearest-subtopic fallback) rather than apologising or inventing content

### Requirement: Bare capability question gets a short category-level overview

The orchestrator SHALL answer a bare capability question ("what can you do?") with a single authored category-level overview (music/radio, timers, weather, house, shopping list, maths) of roughly 15 seconds spoken length, ending with an invitation to ask a topic question (e.g. "ask me how do timers work for more"). The overview SHALL NOT enumerate individual tools.

#### Scenario: "what can you do?" speaks the overview

- **WHEN** the user asks "what can you do?" and the model selects `help` with no topic
- **THEN** the orchestrator speaks the authored overview text
- **AND** the overview names capability categories, not the individual tool list

### Requirement: Help content lives beside the capability it describes

Each skill that offers help SHALL contribute its help content (topic, subtopics, authored spoken text, example phrasings) through the same skill-registration seam that contributes its prompt fragment, so the help surface is assembled from registered skills and cannot drift from the actual tool surface. A skill with no help content contributes nothing.

#### Scenario: Help topics are assembled from registered skills

- **WHEN** the orchestrator boots and assembles the help skill's topic set
- **THEN** every topic comes from a registered skill's help contribution
- **AND** no topic exists for a capability that is not registered

#### Scenario: The no-route teaching backstop reuses the authored capability categories

- **WHEN** the orchestrator needs the spoken wording for an off-menu request it could not route to any tool
- **THEN** that wording is composed from the same authored capability-category list the voice-help overview speaks, not a forked copy
- **AND** a test fails if it names a category the authored overview does not name

### Requirement: Taught phrasings must parse

Every example phrasing taught in authored help content SHALL parse through the real intent-extraction surface to the tool the doc claims it triggers, enforced by an automated test so docs cannot rot as prompts evolve. Until the multi-timer intent surface lands (`.scratch/timer-improvements/05`), the timers "multiple" doc SHALL only teach the "set a new timer …" phrasing.

#### Scenario: Closed-loop phrasing test gates authored docs

- **WHEN** the opt-in closed-loop check (`RADIOBOX_RUN_HELP_CLOSED_LOOP=1`, live intent model resident) runs over all authored help docs
- **THEN** each taught phrasing produces the expected tool call from the intent extractor
- **AND** a doc teaching a phrasing that parses to a different tool fails that check
- **AND** the default offline test suite fails if a timers doc teaches a known mis-parsing phrasing (e.g. "set another timer…" → `extend_timer`)

### Requirement: Help never steals action turns

Question-shaped commands SHALL still perform their action: "can you set a timer for five minutes?" sets a timer, "can you play radio 4?" plays Radio 4. The help prompt fragment SHALL carry positive/negative few-shot examples to preserve this, and a help answer SHALL never be spoken in place of an available action.

#### Scenario: Question-shaped command performs the action

- **WHEN** the user asks "can you set a timer for five minutes?"
- **THEN** the timer is set (the `start_timer` tool fires)
- **AND** no help answer is spoken

#### Scenario: Existing-intent corpus does not regress

- **WHEN** the utterance corpus replay runs with the help fragment added to the aggregator union, per-quant against the prod nvfp4 model
- **THEN** no existing intent regresses relative to the pre-help baseline
