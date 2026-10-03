## MODIFIED Requirements

### Requirement: Orchestrator delegates all Tier 3 work to the resolver via `POST /resolve`
The orchestrator SHALL delegate Tier 3 browser automation entirely to the resolver via the `content-resolution-service` capability's `POST /resolve` endpoint. The orchestrator SHALL NOT call `/navigate`, `/action`, `/snapshot`, `/playback/*`, `/resolve/on-demand`, or `/evaluate` directly. Those endpoints remain available on the resolver for resolver-internal use, debug tooling, and tests, but they are no longer the contract any external caller depends on.

#### Scenario: Orchestrator's Tier 3 entry is `POST /resolve`
- **WHEN** the orchestrator receives an MCP tool call that requires Tier 3 (e.g. `play_audio`)
- **THEN** the orchestrator's only call against the resolver is `POST /resolve`
- **AND** the orchestrator does NOT issue `/navigate`, `/action`, `/snapshot`, `/playback/play`, `/playback/pause`, `/playback/stop`, `/playback/state`, or `/resolve/on-demand`

#### Scenario: Resolver-internal use of the a11y-tree primitives is preserved
- **WHEN** the resolver's own Tier 3 implementation needs to navigate, snapshot, click, or query playback state to do its job
- **THEN** it MAY use the existing `/navigate`, `/action`, `/snapshot`, `/playback/*`, and `/evaluate` handlers via in-process function calls (no self-HTTP)
- **AND** those handlers SHALL continue to behave per the slice-3/4 specs for the primitives themselves
