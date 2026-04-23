## MODIFIED Requirements

### Requirement: Tier ordering by content type
The orchestrator SHALL try tiers in order of simplicity for each content type, using URL-producing paths that can feed host-local playback.

#### Scenario: Live radio tier order uses URL-producing Tier 2 first
- **WHEN** a live radio request is received
- **THEN** the orchestrator tries Tier 2 live-radio resolution first
- **AND** Tier 2 produces a deterministic streamable DASH manifest URL derived from the canonical BBC station ID suitable for host-local playback
- **AND** the orchestrator falls back to Tier 3 browser-assisted resolution if Tier 2 cannot produce a usable URL (e.g. station not in deterministic list)

#### Scenario: Podcast tier order
- **WHEN** a podcast request is received
- **THEN** the orchestrator tries Tier 1 (RSS feed, no VPN) first
- **AND** falls back to Tier 3 (vm-service browser) if Tier 1 fails

#### Scenario: On-demand programme tier order prefers browser-assisted metadata resolution
- **WHEN** an on-demand programme request is received
- **THEN** the orchestrator uses Tier 3 browser-assisted resolution to obtain programme metadata (explicit VPID) required for URL resolution
- **AND** uses Tier 2 media resolution with that VPID to obtain a playable stream URL via MediaSelector
- **AND** reports failure if either stage fails after configured retries/fallbacks