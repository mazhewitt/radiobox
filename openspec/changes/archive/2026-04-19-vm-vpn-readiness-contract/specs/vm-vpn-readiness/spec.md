# vm-vpn-readiness

## Purpose
Describe the VM service's VPN readiness capability, allowing the orchestrator to check VPN connectivity status before attempting Tier 2 (API) or Tier 3 (browser automation) operations.

## ADDED Requirements

### Requirement: Report current VPN readiness
The VM service SHALL expose an HTTP endpoint that reports whether a UK VPN connection is currently active.

#### Scenario: VPN is connected
- **WHEN** a GET request is made to `/vm/vpn-readiness`
- **AND** the VM has an active VPN connection to a UK server
- **THEN** the response includes `{ "connected": true, "detected_country": "GB", "last_check": "2026-04-19T10:30:00Z" }`
- **AND** the HTTP status is 200

#### Scenario: VPN is disconnected
- **WHEN** a GET request is made to `/vm/vpn-readiness`
- **AND** the VM does not have an active VPN connection
- **THEN** the response includes `{ "connected": false, "detected_country": null, "last_check": "2026-04-19T10:30:00Z" }`
- **AND** the HTTP status is 200

#### Scenario: VPN status check times out
- **WHEN** a GET request is made to `/vm/vpn-readiness`
- **AND** the VPN status check takes longer than 5 seconds
- **THEN** the service returns `{ "connected": false, "reason": "check_timeout", "last_check": "..." }`
- **AND** the HTTP status is 200 (not an error, to avoid blocking orchestrator requests)

#### Scenario: Response is valid even with stale cached status
- **WHEN** a GET request is made to `/vm/vpn-readiness`
- **THEN** the response always includes a `last_check` timestamp
- **AND** the timestamp reflects when the VPN status was last verified (may be up to 10 seconds old due to caching)
- **AND** callers can use this timestamp to decide whether to retry or fall back to Tier 1

### Requirement: VPN status is queryable on demand
The orchestrator SHALL be able to query VPN status synchronously before delegating Tier 2 or Tier 3 requests.

#### Scenario: Orchestrator checks VPN before Tier 2 API call
- **WHEN** the orchestrator receives a content request that requires Tier 2 (BBC API)
- **AND** makes a synchronous GET request to `/vm/vpn-readiness`
- **AND** receives `{ "connected": true, "detected_country": "GB" }`
- **THEN** the orchestrator proceeds with the Tier 2 API call

#### Scenario: Orchestrator falls back to Tier 1 when VPN is unavailable
- **WHEN** the orchestrator receives a content request requiring Tier 2
- **AND** makes a GET request to `/vm/vpn-readiness`
- **AND** receives `{ "connected": false }`
- **THEN** the orchestrator falls back to Tier 1 (RSS)
- **AND** optionally signals to the user that geo-locked content is unavailable
