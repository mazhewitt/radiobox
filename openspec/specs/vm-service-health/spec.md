# resolver-health

## Purpose
Describe the VM service's infrastructure health endpoint, allowing the orchestrator to check VPN and browser process readiness before delegating browser operations.

## Requirements

### Requirement: Report service infrastructure health
The VM service SHALL expose a `GET /health` endpoint that reports VPN and browser process readiness.

The response body has shape:

```
{
  "vpn": {
    "connected": bool,
    "detected_country": string | null,
    "last_check": ISO-8601 timestamp,
    "reason"?: "check_timeout" | "check_failed"
  },
  "browser": {
    "running": bool,
    "reason"?: string
  }
}
```

The endpoint MUST return HTTP 200 for all self-reportable conditions — infrastructure state is carried in the payload, not the status code. Only internal service faults (e.g., the HTTP server itself being unavailable) may produce non-2xx.

#### Scenario: Service is healthy with VPN connected
- **WHEN** a GET request is made to `/health`
- **AND** the VM has an active VPN connection to a UK server
- **AND** the browser process is running
- **THEN** the response body contains `{ "vpn": { "connected": true, "detected_country": "GB", "last_check": "..." }, "browser": { "running": true } }`
- **AND** the HTTP status is 200

#### Scenario: Service is reachable but VPN is disconnected
- **WHEN** a GET request is made to `/health`
- **AND** the VM does not have an active VPN connection
- **AND** the browser process is running
- **THEN** the response body contains `{ "vpn": { "connected": false, "detected_country": null, "last_check": "..." }, "browser": { "running": true } }`
- **AND** the HTTP status is 200

#### Scenario: VPN status check times out
- **WHEN** a GET request is made to `/health`
- **AND** the underlying VPN status check exceeds its timeout
- **THEN** the first response returned after that check completes contains `{ "vpn": { "connected": false, "detected_country": null, "last_check": "...", "reason": "check_timeout" }, ... }`
- **AND** the HTTP status is 200

#### Scenario: Browser process has crashed
- **WHEN** a GET request is made to `/health`
- **AND** the browser process has exited unexpectedly
- **THEN** the response body contains `"browser": { "running": false, "reason": "<diagnostic message>" }`
- **AND** the HTTP status is 200

#### Scenario: VPN status is cached with timestamp
- **WHEN** a GET request is made to `/health`
- **THEN** the response includes a `vpn.last_check` ISO-8601 timestamp
- **AND** the timestamp reflects when VPN status was last verified. `/health` returns the last known status without waiting on a fresh check, so for a caller polling every P seconds it may be up to the cache TTL (10 s) + P + the check timeout (5 s) old: about 30 seconds at the resolver healthcheck's 15 s interval
- **AND** callers can use this timestamp to decide whether to re-check or fall back

### Requirement: Orchestrator gates Tier 2 and Tier 3 on /health
The orchestrator SHALL NOT call the resolver's `/health` before delegating Tier 2 (BBC API) or Tier 3 (browser automation) operations; the resolver checks VPN and browser readiness itself and answers 503 `vpn_unavailable` or `browser_unavailable`, and the orchestrator MUST NOT maintain a separate VPN-only endpoint contract.

#### Scenario: Orchestrator proceeds when VPN and browser are both ready
- **WHEN** the orchestrator receives a request that needs Tier 2 or Tier 3 resolution
- **THEN** the orchestrator delegates it to the resolver (`POST /resolve`, `/resolve/chosen`, `/resolve/candidates` or `/play`) without first calling the resolver's `/health`
- **AND** the resolver checks VPN and browser readiness internally and, when the exit is UK-eligible and the browser is ready, performs the operation

#### Scenario: Resolver refuses on-demand Tier 2 and Tier 3 when VPN is unavailable
- **WHEN** the resolver receives an on-demand request needing Tier 2 or Tier 3
- **AND** its in-netns readiness check reports the exit is not UK-eligible
- **THEN** the resolver does NOT attempt Tier 2 or Tier 3 and returns HTTP 503 with `error.kind: "vpn_unavailable"`, which the orchestrator maps to its envelope error
- **AND** Tier 1 (RSS) candidates are still resolved, since they are not VPN-gated
- **AND** the orchestrator does not consult `/health` to make this decision

#### Scenario: Resolver refuses browser-driven Tier 3 when the browser is down
- **WHEN** the resolver receives a request that needs the browser for Tier 3
- **AND** the browser is not ready
- **THEN** the resolver does NOT attempt the browser operation and returns HTTP 503 with `error.kind: "browser_unavailable"`, which the orchestrator maps to its envelope error
- **AND** requests that do not need the browser (Tier 1 RSS, live radio, brand candidates resolved via the Programmes JSON lookup) are still served
- **AND** the orchestrator does not consult `/health` to make this decision

#### Scenario: Unreachable resolver /health does not gate delegation
- **WHEN** the resolver's `/health` returns a non-2xx status or a network error
- **THEN** the orchestrator's own `/health` reports the `resolver` dependency as `reachable: false` with a `reason`
- **AND** the orchestrator does not use that result to skip or reroute content requests; a request that cannot reach the resolver fails with `resolver_unreachable`
