## ADDED Requirements

### Requirement: control_lights tool schema is assembled from the live zone roster and colour vocabulary

The `control_lights_zone_set` tool schema and prompt fragment SHALL be assembled from runtime state rather than static examples: the `zone` parameter SHALL be built from the live set of configured zone canonical names, and the colour guidance SHALL carry the known colour / white-tone / scene vocabulary derived from the colour-resolution tables. The prompt SHALL instruct the LLM to map a spoken room to the closest configured zone and to map a spoken colour to the closest entry in the supplied vocabulary. This keeps the LLM-facing vocabulary in lock-step with the orchestrator's actual zones and resolvable colours, so it cannot drift from the resolution logic.

On the orchestrator path the zone roster SHALL come from the skill's live `LightsRuntime`. On the static `default_intent_*` path (CLI / eval, which has no live runtime) the schema SHALL carry the colour vocabulary and a representative zone list.

#### Scenario: Zone parameter reflects the configured zones

- **WHEN** the control_lights tool schema is assembled on the orchestrator path with zones `[kitchen, balcony, living room]` configured
- **THEN** the `zone` parameter presents those configured canonical names to the LLM

#### Scenario: Colour vocabulary in the schema matches the resolver

- **WHEN** the control_lights tool schema is assembled
- **THEN** the colour vocabulary it presents is derived from the colour-resolution tables
- **AND** every colour name it lists is resolvable by the orchestrator's colour resolver

#### Scenario: Static intent path carries vocabulary without a live roster

- **WHEN** the static `default_intent_tools` / `default_intent_prompt` surface is assembled with no live runtime
- **THEN** the control_lights schema carries the colour vocabulary and a representative zone list
