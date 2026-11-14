## MODIFIED Requirements

### Requirement: Bare capability question gets a short category-level overview

The orchestrator SHALL answer a bare capability question ("what can you do?") with a single authored category-level overview (music/radio, timers, weather, house, shopping list, maths, general questions) of roughly 15 seconds spoken length, ending with an invitation to ask a topic question (e.g. "ask me how do timers work for more"). The overview SHALL NOT enumerate individual tools.

#### Scenario: "what can you do?" speaks the overview

- **WHEN** the user asks "what can you do?" and the model selects `help` with no topic
- **THEN** the orchestrator speaks the authored overview text
- **AND** the overview names capability categories, not the individual tool list
