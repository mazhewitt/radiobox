## MODIFIED Requirements

### Requirement: VPN readiness pre-flight is internal to the resolver

The resolver SHALL gate Tier 2 and Tier 3 paths on Gluetun being connected (the resolver lives in Gluetun's netns, so this is an introspective check). The orchestrator SHALL NOT pre-flight `/health` against the resolver before calling `/resolve`; the resolver SHALL surface VPN unavailability as a typed error response.

#### Scenario: Gluetun is connected and Tier 2/3 proceeds

- **WHEN** the resolver receives a `/resolve` request requiring Tier 2 or Tier 3
- **AND** Gluetun's connectivity probe (HTTP geo-IP probe via the in-netns interface, cached for ~10s) reports `GB`
- **THEN** the resolver attempts the requested tier
- **AND** does not call back to the orchestrator for any health gate

#### Scenario: Gluetun is not connected and on-demand is blocked

- **WHEN** the resolver receives a `/resolve` request requiring on-demand Tier 2 or Tier 3
- **AND** the in-netns geo-IP probe fails or returns a non-`GB` country
- **THEN** the response is HTTP 503 with body `{ "error": { "kind": "vpn_unavailable", "message": "..." } }`
- **AND** Tier 1 (RSS) requests are still served (they do not require VPN)

#### Scenario: Gluetun is not connected but live radio still plays

- **WHEN** the resolver receives a live-radio `/resolve` or `/play` request
- **AND** the in-netns geo-IP probe fails or returns a non-`GB` country, other than a timeout covered by the next scenario
- **THEN** the response is HTTP 200 carrying the deterministic WW manifest URL for that station
- **AND** NOT HTTP 503 — live radio does not require a UK-eligible exit

Note the readiness signal is BBC's own `X-Ip_is_uk_combined`, not geolocation:
an exit can report `detected_country: "GB"` and still be scored non-UK when BBC
classifies the address as datacentre/VPN. `connected: false` with
`detected_country: "GB"` is exactly that case and SHALL trigger degraded mode.

#### Scenario: A readiness timeout shortly after a good UK answer does not degrade live radio

- **WHEN** the resolver receives a live-radio `/resolve` or `/play` request
- **AND** the probe timed out, the last positive UK answer is at most 10 minutes old, and fewer than 3 consecutive probes have timed out
- **THEN** the response carries the UK manifest URL, not the WW one
- **AND** the readiness value itself (as `/health` and the readiness log line report it) stays `connected: false`, `reason: "check_timeout"`
- **AND** the on-demand Tier 2/3 gate is unaffected: it still requires a positive UK answer and returns `vpn_unavailable` otherwise

#### Scenario: Concurrent readiness checks share one probe

- **WHEN** several callers need readiness while the cached value is stale
- **THEN** they share a single in-flight probe rather than each starting their own

#### Scenario: Browser is unavailable and Tier 3 is blocked

- **WHEN** the resolver receives a `/resolve` request that requires Tier 3
- **AND** the resolver's CDP connection to Chromium is not reachable (browser container down, CDP bridge broken)
- **THEN** the response is HTTP 503 with body `{ "error": { "kind": "browser_unavailable", "message": "..." } }`
- **AND** the resolver's `/health` reports `browser.running: false`

### Requirement: Resolver `/health` reports tier-level readiness

The resolver SHALL expose `GET /health` returning `{ resolver: { running, version }, vpn: { connected, detected_country, last_check }, browser: { running, reason }, session: { authenticated, email } }`. The endpoint SHALL return HTTP 200 even when individual subsystems are down. The `vpn` block SHALL be the last known readiness: `/health` SHALL NOT wait on a fresh readiness probe when a previous answer exists, and SHALL instead start a background refresh when that answer is stale. Only the first call after startup, with no answer yet, waits on the (bounded) probe. The orchestrator's MCP `/health` aggregator SHALL include this body in its `vm_service` field (or rename the field to `resolver` — orchestrator-side decision documented in design).

#### Scenario: Resolver `/health` reports the cumulative tier readiness

- **WHEN** an operator GETs `/health` on the resolver
- **THEN** the response includes `vpn.connected` (Tier 2/3 readiness), `browser.running` (Tier 3 readiness), and `session.authenticated` (exclusives readiness)
- **AND** the response is 200 even when one or more of those subsystems is down (the body describes the state)
- **AND** the response shape is byte-compatible with what the orchestrator's `/health` aggregation expects

#### Scenario: A slow readiness probe does not stall `/health`

- **WHEN** an operator or healthcheck GETs `/health` while the cached readiness is stale and the new probe is slow or hanging
- **THEN** the response returns promptly with the last known `vpn` block, in the same shape
- **AND** the probe's result appears in a later `/health` response once it lands
