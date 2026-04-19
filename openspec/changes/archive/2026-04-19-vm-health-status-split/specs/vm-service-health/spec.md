# vm-service-health

## Purpose
Describe the VM service's infrastructure health endpoint, allowing the orchestrator to check VPN and browser process readiness before delegating browser operations.

## ADDED Requirements

### Requirement: Report service infrastructure health
The VM service SHALL expose an HTTP endpoint that reports VPN and browser process readiness.

#### Scenario: Service is healthy with VPN connected
- **WHEN** a GET request is made to `/health`
- **AND** the VM has an active VPN connection to a UK server
- **AND** the browser process is running
- **THEN** the response includes `{ "vpn": { "connected": true, "detected_country": "GB", "last_check": "2026-04-19T10:30:00Z" }, "browser": { "running": true, "binary": { "path": "/usr/bin/chromium", "version": "Chromium 147.0.7727.55" } } }`
- **AND** the HTTP status is 200

#### Scenario: Service is healthy but VPN is disconnected
- **WHEN** a GET request is made to `/health`
- **AND** the VM does not have an active VPN connection
- **AND** the browser process is still running
- **THEN** the response includes `{ "vpn": { "connected": false, "detected_country": null, "last_check": "2026-04-19T10:30:00Z" }, "browser": { "running": true, ... } }`
- **AND** the HTTP status is 200

#### Scenario: Service is unhealthy with browser crashed
- **WHEN** a GET request is made to `/health`
- **AND** the browser process has exited unexpectedly
- **THEN** the response includes `{ "vpn": { ... }, "browser": { "running": false, "reason": "process_crashed" } }`
- **AND** the HTTP status is 200 (health check itself succeeds; the infrastructure condition is the payload)

#### Scenario: VPN status check is cached with timestamp
- **WHEN** a GET request is made to `/health`
- **THEN** the response includes a `vpn.last_check` timestamp
- **AND** the timestamp reflects when VPN status was last verified (may be up to 2 seconds old due to caching)
- **AND** callers can use this timestamp to decide whether to re-check or fall back

#### Scenario: Orchestrator checks health before browser operation
- **WHEN** the orchestrator receives a request for Tier 3 content (browser automation required)
- **AND** makes a GET request to `/health`
- **AND** receives `{ "vpn": { "connected": true, "detected_country": "GB" }, "browser": { "running": true } }`
- **THEN** the orchestrator proceeds with browser automation

#### Scenario: Orchestrator falls back when VPN is unavailable
- **WHEN** the orchestrator makes a GET request to `/health`
- **AND** receives `{ "vpn": { "connected": false }, "browser": { ... } }`
- **THEN** the orchestrator does NOT delegate browser operations
- **AND** falls back to Tier 1 or Tier 2 if available

#### Scenario: Orchestrator falls back when browser is down
- **WHEN** the orchestrator makes a GET request to `/health`
- **AND** receives `{ "vpn": { "connected": true }, "browser": { "running": false } }`
- **THEN** the orchestrator does NOT delegate browser operations
- **AND** falls back to lower tiers
- **AND** may trigger a browser restart request
