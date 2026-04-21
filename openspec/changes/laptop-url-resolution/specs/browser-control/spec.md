## ADDED Requirements

### Requirement: Resolve on-demand programme metadata for orchestrator playback
The service SHALL expose an on-demand resolver contract that returns machine-usable programme metadata (including mandatory VPID) for orchestrator Tier 3 delegation.

#### Scenario: Resolve query to programme metadata
- **WHEN** a GET request is made to `/resolve/on-demand?query=desert%20island%20discs`
- **THEN** the service performs browser-assisted lookup on BBC Sounds
- **AND** returns a JSON payload containing resolved programme metadata including title, programme ID, and explicit VPID required for subsequent media resolution

#### Scenario: Resolve query with no matching programme
- **WHEN** a GET request is made to `/resolve/on-demand` with a query that yields no matches
- **THEN** the service returns a not-found response with a descriptive reason
- **AND** does not return guessed or partial identifiers

#### Scenario: Resolve fails due to browser/VPN unavailability
- **WHEN** a GET request is made to `/resolve/on-demand`
- **AND** the browser session is unavailable or VPN preconditions for BBC access are not met
- **THEN** the service returns an error response that distinguishes infrastructure unavailability from content-not-found
- **AND** includes diagnostics suitable for orchestrator fallback decisions
