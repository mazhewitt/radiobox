# vm-tier2-api-access

## Purpose
Describe the orchestrator's contract for delegating Tier 2 (BBC API) requests to the VM service, with explicit VPN requirements.

## ADDED Requirements

### Requirement: Orchestrator validates VPN before Tier 2 API access
The orchestrator SHALL check VPN readiness before delegating Tier 2 BBC API requests to the VM service.

#### Scenario: VPN is available, Tier 2 API request proceeds
- **WHEN** the orchestrator receives a request for Tier 2 content (BBC API access required)
- **AND** makes a GET request to `/vm/vpn-readiness`
- **AND** receives `{ "connected": true, "detected_country": "GB" }`
- **THEN** the orchestrator delegates the API request to the VM service via HTTP proxy or direct call
- **AND** the VM service processes the request to the BBC API assuming UK geographic access

#### Scenario: VPN is not available, Tier 2 API request is not attempted
- **WHEN** the orchestrator receives a Tier 2 request
- **AND** makes a GET request to `/vm/vpn-readiness`
- **AND** receives `{ "connected": false }`
- **THEN** the orchestrator does NOT attempt the Tier 2 API request
- **AND** falls back to Tier 1 (RSS-based content)
- **AND** optionally notifies the user that some features require geographic access

#### Scenario: VPN status cannot be determined, Tier 2 API request is deferred
- **WHEN** the orchestrator makes a GET request to `/vm/vpn-readiness`
- **AND** the request fails or returns an inconclusive status
- **THEN** the orchestrator treats VPN as unavailable
- **AND** does not delegate Tier 2 API requests
- **AND** falls back to Tier 1
- **AND** optionally logs the VPN check failure for debugging
