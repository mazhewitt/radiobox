# content-resolution

## Purpose
Select the simplest content tier that can fulfil a playback request, falling back to more complex tiers on failure.
## Requirements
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

### Requirement: Orchestrator validates VPN before Tier 2 API access
The orchestrator SHALL check VPN readiness (via the vm-service `/health` endpoint) before delegating Tier 2 BBC API requests.

#### Scenario: VPN is available, Tier 2 API request proceeds
- **WHEN** the orchestrator receives a request for Tier 2 content (BBC API access required)
- **AND** makes a GET request to `/health`
- **AND** the response contains `{ "vpn": { "connected": true, "detected_country": "GB" }, ... }`
- **THEN** the orchestrator delegates the API request to the VM service via HTTP proxy or direct call
- **AND** the VM service processes the request to the BBC API assuming UK geographic access

#### Scenario: VPN is not available, Tier 2 API request is not attempted
- **WHEN** the orchestrator receives a Tier 2 request
- **AND** makes a GET request to `/health`
- **AND** the response contains `{ "vpn": { "connected": false }, ... }`
- **THEN** the orchestrator does NOT attempt the Tier 2 API request
- **AND** falls back to Tier 1 (RSS-based content)
- **AND** optionally notifies the user that some features require geographic access

#### Scenario: Health check cannot be determined, Tier 2 API request is deferred
- **WHEN** the orchestrator makes a GET request to `/health`
- **AND** the request fails or returns a non-2xx status
- **THEN** the orchestrator treats VPN as unavailable
- **AND** does not delegate Tier 2 API requests
- **AND** falls back to Tier 1
- **AND** optionally logs the health check failure for debugging

