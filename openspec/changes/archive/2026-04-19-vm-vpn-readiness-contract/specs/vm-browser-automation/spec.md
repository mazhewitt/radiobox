# vm-browser-automation

## Purpose
Describe the orchestrator's contract for delegating Tier 3 browser automation tasks to the VM service, with explicit VPN requirements.

## ADDED Requirements

### Requirement: Orchestrator validates VPN before browser automation
The orchestrator SHALL check VPN readiness before delegating Tier 3 browser automation requests to the VM service.

#### Scenario: VPN is available, browser automation proceeds
- **WHEN** the orchestrator receives a request for Tier 3 content (browser automation required)
- **AND** makes a GET request to `/vm/vpn-readiness`
- **AND** receives `{ "connected": true, "detected_country": "GB" }`
- **THEN** the orchestrator delegates the browser automation task to the VM service (e.g., POST to `/navigate`, `/action`, `/playback/play`)
- **AND** the VM service processes the request assuming BBC Sounds is geographically accessible

#### Scenario: VPN is not available, browser automation is skipped
- **WHEN** the orchestrator receives a Tier 3 request
- **AND** makes a GET request to `/vm/vpn-readiness`
- **AND** receives `{ "connected": false }`
- **THEN** the orchestrator does NOT delegate the browser task
- **AND** falls back to Tier 1 or Tier 2 if available
- **AND** optionally notifies the user that playback requires geographic access (VPN)

#### Scenario: VPN status is unknown (timeout), browser automation is blocked
- **WHEN** the orchestrator makes a GET request to `/vm/vpn-readiness`
- **AND** the request times out or returns a timeout indicator
- **THEN** the orchestrator treats VPN as unavailable for that request
- **AND** does not delegate browser automation tasks
- **AND** falls back to lower tiers
