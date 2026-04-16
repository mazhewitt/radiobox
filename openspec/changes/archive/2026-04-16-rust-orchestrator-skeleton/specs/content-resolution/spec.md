# content-resolution

## Purpose
Select the simplest content tier that can fulfil a playback request, falling back to more complex tiers on failure.

## Requirements

### Requirement: Tier ordering by content type
The orchestrator SHALL try tiers in order of simplicity for each content type.

#### Scenario: Live radio tier order
- **WHEN** a live radio request is received
- **THEN** the orchestrator tries Tier 2 (BBC API via SOCKS proxy) first
- **AND** falls back to Tier 3 (vm-service browser) if Tier 2 fails

#### Scenario: Podcast tier order
- **WHEN** a podcast request is received
- **THEN** the orchestrator tries Tier 1 (RSS feed, no VPN) first
- **AND** falls back to Tier 3 (vm-service browser) if Tier 1 fails

#### Scenario: On-demand programme tier order
- **WHEN** an on-demand programme request is received
- **THEN** the orchestrator tries Tier 2 (BBC API via SOCKS proxy) first
- **AND** falls back to Tier 3 (vm-service browser) if Tier 2 fails

### Requirement: Fallback behaviour
The orchestrator SHALL distinguish between retriable and terminal failures.

#### Scenario: Network/proxy failure triggers fallback
- **WHEN** a tier fails due to network error, proxy unavailable, or geo-block
- **THEN** the orchestrator logs the failure reason
- **AND** attempts the next tier

#### Scenario: Content not found does not trigger fallback
- **WHEN** a tier returns a definitive "not found" (HTTP 404, empty results)
- **AND** the content type matches the tier's capability (e.g. Tier 2 for live radio)
- **THEN** the orchestrator reports the content as not found
- **AND** does not fall back (the content won't exist in a lower tier either)

#### Scenario: All tiers exhausted
- **WHEN** all applicable tiers have been tried and failed
- **THEN** the orchestrator reports an error summarising which tiers were tried and why each failed
