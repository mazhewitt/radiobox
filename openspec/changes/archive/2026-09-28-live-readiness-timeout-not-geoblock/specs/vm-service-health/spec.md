## MODIFIED Requirements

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
