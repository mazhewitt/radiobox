## MODIFIED Requirements

### Requirement: Non-timer utterances continue to use existing tool handlers

Utterances that don't match a timer tool SHALL be dispatched by Gemma to the appropriate non-timer tool (`play_live_radio`, `play_audio`, `playback_control`, `now_playing`, `add_to_shopping_list`) and handled by the existing arms in `execute_voice_resolved_command`. No special "timer-vocab reject" path SHALL exist — the seven timer tools coexist with the non-timer tools in Gemma's function-calling surface, and tool selection is Gemma's responsibility.

#### Scenario: Non-timer utterance dispatches as today

- **WHEN** the user says "Hey Jarvis, play Radio 4"
- **THEN** Gemma selects `play_live_radio(station="Radio 4", heard_text=...)`
- **AND** the orchestrator dispatches via the existing `execute_voice_play` arm

#### Scenario: Out-of-scope utterance refuses (per system prompt)

- **WHEN** the user says "Hey Jarvis, what's the weather"
- **THEN** Gemma refuses in one short sentence per the system prompt's out-of-scope rule
- **AND** the orchestrator returns an error response per the existing no-tool-call behaviour
