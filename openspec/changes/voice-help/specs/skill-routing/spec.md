## ADDED Requirements

### Requirement: Help tool joins the aggregator union without stealing action turns

The help skill SHALL contribute its `system_prompt_fragment()` and the `help` tool to the LLM aggregator union (`LlmAggregate::from_registry`) like any other registered skill. It SHALL NOT register a regex claim and SHALL NOT appear in the picker's advertised option set — help questions reach it only through the aggregator. Adding the help fragment SHALL NOT change the routing of any existing claimed, picked, or aggregated intent: question-shaped commands ("can you play radio 4?") continue to route to their action tool.

#### Scenario: Aggregator tool union includes help

- **WHEN** the aggregator skill's tool list is assembled at boot with the help skill registered
- **THEN** it contains `help`
- **AND** the picker prompt's option set does NOT include the help skill

#### Scenario: Claimed routes are unaffected by the help fragment

- **WHEN** an utterance matches an existing regex claim (e.g. "back to live", "play the Beatles on Spotify")
- **THEN** the claiming skill dispatches exactly as before
- **AND** the aggregator (and therefore the help tool) is never consulted
