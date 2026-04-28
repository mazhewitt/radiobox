# content-resolution

## Purpose
Select the simplest content tier that can fulfil a playback request, falling back to more complex tiers on failure.
## Requirements
### Requirement: Tier ordering by content type
The resolver SHALL try tiers in order of simplicity for each content type, using URL-producing paths that can feed orchestrator-side playback for the duration of slice 6 (slice 7 demotes URL-returning behaviour).

#### Scenario: Live radio tier order uses URL-producing Tier 2 first
- **WHEN** the resolver receives `POST /resolve { kind: "live_radio", name: "..." }`
- **THEN** the resolver tries Tier 2 live-radio resolution first
- **AND** Tier 2 produces a deterministic streamable DASH manifest URL derived from the canonical BBC station ID
- **AND** the resolver falls back to Tier 3 browser-assisted resolution if Tier 2 cannot produce a usable URL (e.g. station not in deterministic list)

#### Scenario: Podcast tier order
- **WHEN** the resolver receives `POST /resolve { kind: "podcast", name: "..." }`
- **THEN** the resolver tries Tier 1 (RSS feed, no VPN) first
- **AND** falls back to Tier 3 (in-process browser) if Tier 1 fails

#### Scenario: On-demand programme tier order prefers browser-assisted metadata resolution
- **WHEN** the resolver receives `POST /resolve { kind: "on_demand", name: "..." }`
- **THEN** the resolver uses Tier 3 browser-assisted resolution to obtain programme metadata (explicit VPID) required for URL resolution
- **AND** uses Tier 2 media resolution with that VPID to obtain a playable stream URL via MediaSelector
- **AND** the MediaSelector call uses the in-process BBC ID session for exclusive content (no cross-service cookie handoff)
- **AND** reports failure if either stage fails after configured retries/fallbacks

### Requirement: Fallback behaviour
The resolver SHALL distinguish between retriable and terminal failures and SHALL surface fallback decisions in its log line and in the structured `tried` field of any error response.

#### Scenario: Network/proxy failure triggers fallback
- **WHEN** a tier fails due to network error, browser unavailable, or geo-block
- **THEN** the resolver logs the failure reason
- **AND** attempts the next tier
- **AND** records the attempted-tier reason in the response's `tried` field if all tiers eventually fail

#### Scenario: Content not found does not trigger fallback
- **WHEN** a tier returns a definitive "not found" (HTTP 404, empty results, no matching station/programme/podcast)
- **AND** the content type matches the tier's capability
- **THEN** the resolver reports the content as not found (HTTP 404, `error.kind: "unknown_entity"`)
- **AND** does not fall back

#### Scenario: All tiers exhausted
- **WHEN** all applicable tiers have been tried and failed
- **THEN** the resolver reports HTTP 422 with `error.kind: "tier_exhausted"` and a `tried` array enumerating each tier and its failure reason

### Requirement: Resolver validates VPN before Tier 2 API access
The resolver SHALL check VPN readiness before performing Tier 2 BBC API requests. Because the resolver lives inside Gluetun's `bbc` netns, the check is introspective (an in-netns geo-IP probe cached for ~10s) rather than a cross-service `/health` call. The orchestrator SHALL NOT make a VPN pre-flight before calling the resolver; the resolver surfaces the state via typed error responses.

#### Scenario: VPN is available, Tier 2 API request proceeds
- **WHEN** the resolver receives a request requiring Tier 2 (BBC API access required)
- **AND** the in-netns geo-IP probe confirms `GB`
- **THEN** the resolver performs the MediaSelector call directly from inside `bbc`
- **AND** the response is processed assuming UK geographic access

#### Scenario: VPN is not available, Tier 2 API request is not attempted
- **WHEN** the resolver receives a Tier 2 request
- **AND** the in-netns geo-IP probe fails or returns a non-`GB` country
- **THEN** the resolver does NOT attempt the Tier 2 API request
- **AND** falls back to Tier 1 (RSS-based content) for podcasts (which does not require VPN)
- **OR** returns HTTP 503 with `error.kind: "vpn_unavailable"` for live-radio and on-demand requests that cannot be served by Tier 1

#### Scenario: Health check cannot be determined, Tier 2 API request is deferred
- **WHEN** the in-netns geo-IP probe times out or errors
- **THEN** the resolver treats VPN as unavailable
- **AND** does not attempt Tier 2 / Tier 3 paths that require it
- **AND** falls back to Tier 1 if applicable, otherwise returns HTTP 503

### Requirement: Orchestrator delegates all content resolution to the resolver

The orchestrator SHALL delegate every content-resolution operation (live radio, podcast, on-demand) to the resolver via `POST /resolve`. The orchestrator SHALL NOT contain Tier 1 RSS, Tier 2 MediaSelector, Tier 3 browser-driving code, BBC ID cookies, or tier-selection logic. The orchestrator's only job in the resolution pipeline is to translate MCP tool inputs into `content_ref` shapes, post them to the resolver, and translate the response into the slice-5 MCP envelope.

#### Scenario: Orchestrator has no resolution-tier code

- **WHEN** an operator inspects `crates/radiobox-orchestrator/src/`
- **THEN** there are no `tier1_rss.rs`, `tier2_api.rs`, or `tier3_browser.rs` files in production paths
- **AND** the orchestrator's only resolution module is a thin HTTP client targeting `${RESOLVER_URL}/resolve`

#### Scenario: MCP envelope shape is unchanged

- **WHEN** an MCP client calls `POST /mcp/tools/play_live_radio { "station": "radio4", "heard_text": "..." }`
- **THEN** the orchestrator posts `{ "kind": "live_radio", "name": "radio4" }` to the resolver
- **AND** maps the resolver response into the slice-5 envelope `{ ok, tool, result, error }` with the same fields the slice-5 contract test asserts

#### Scenario: Resolver-unreachable surfaces as a typed error

- **WHEN** the orchestrator's HTTP call to the resolver times out, connect-refuses, or returns a non-2xx body that doesn't match the documented error schema
- **THEN** the orchestrator's MCP envelope reports `ok: false` with `error.kind: "resolver_unreachable"` (HTTP 503) for connection-level failures
- **OR** maps the resolver's typed error (`unknown_entity`, `tier_exhausted`, `vpn_unavailable`, `browser_unavailable`, `upstream_bad`, `validation`) into the corresponding MCP envelope kind

