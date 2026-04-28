# content-resolution-service Specification

## Purpose
TBD - created by archiving change resolver-consolidation. Update Purpose after archive.
## Requirements
### Requirement: Resolver exposes a single content-resolution endpoint

The resolver service SHALL expose `POST /resolve` accepting a JSON `content_ref` body and returning a JSON `Resolved` body. The endpoint SHALL be the canonical orchestrator-facing entry point for all content resolution and SHALL replace direct orchestrator calls to MediaSelector, RSS, or vm-service `/playback/*` and `/resolve/on-demand`.

#### Scenario: Live radio request returns a Tier 2 DASH manifest URL

- **WHEN** the orchestrator sends `POST /resolve` with body `{ "kind": "live_radio", "name": "radio4" }`
- **THEN** the response is HTTP 200
- **AND** the body matches `{ "tier": "tier2", "title": <string>, "stream_url": "https://a.files.bbci.co.uk/.../bbc_radio_fourfm.mpd", "expires_at": null, "programme_id": null, "vpid": null }`
- **AND** the `stream_url` is the slice-1 deterministic DASH manifest URL byte-for-byte (the manifest URL is unchanged from the pre-consolidation behaviour)

#### Scenario: Podcast request returns a Tier 1 RSS enclosure URL

- **WHEN** the orchestrator sends `POST /resolve` with body `{ "kind": "podcast", "name": "the-news-quiz" }`
- **THEN** the response is HTTP 200
- **AND** the body has `tier: "tier1"`
- **AND** the `stream_url` is the latest enclosure URL from the corresponding BBC RSS feed (the URL the pre-consolidation orchestrator's `tier1_rss` module would have produced for the same input)

#### Scenario: On-demand programme request returns a Tier 3 HLS URL

- **WHEN** the orchestrator sends `POST /resolve` with body `{ "kind": "on_demand", "name": "Desert Island Discs" }`
- **THEN** the resolver performs a browser-assisted lookup to obtain the programme VPID, then a MediaSelector call (sharing the in-process BBC ID session for exclusives) to obtain the HLS URL
- **AND** the response is HTTP 200 with `tier: "tier3"`, the programme title, the MediaSelector HLS URL as `stream_url`, the resolved VPID, and the canonical programme ID
- **AND** the same HLS URL byte-for-byte that today's orchestrator + vm-service pair would produce for that programme

#### Scenario: BBC Sounds exclusive resolves end-to-end

- **WHEN** the resolver has a populated `bbc-storage-state.json` (authenticated BBC ID session)
- **AND** the orchestrator sends `POST /resolve` with `{ "kind": "on_demand", "name": "<an exclusive programme>" }`
- **THEN** the MediaSelector call inside the resolver process uses the in-process cookie jar and is admitted by BBC's session check
- **AND** the response is HTTP 200 with a playable `stream_url`
- **AND** no cross-service cookie handoff or orchestrator-side cookie state is involved

### Requirement: Tier ordering and fallback are owned by the resolver

The resolver SHALL implement the same tier ordering and fallback semantics that previously lived in `crates/radiobox-orchestrator/src/resolve.rs`: live radio tries Tier 2 then falls back to Tier 3; podcasts try Tier 1 then fall back to Tier 3; on-demand uses Tier 3 metadata then Tier 2 media-selector. Network/proxy failures fall back to the next tier; definitive "not found" responses do NOT fall back. The resolver SHALL log every tier transition with a structured reason line so that orchestrator-side debugging does not require resolver shell access.

#### Scenario: Tier 2 transient failure falls back to Tier 3 for live radio

- **WHEN** the resolver's Tier 2 deterministic-URL step fails (e.g. the station is not in the deterministic list)
- **THEN** the resolver falls back to Tier 3 (browser-driven live-radio resolution)
- **AND** logs include both the Tier 2 failure reason and the Tier 3 attempt
- **AND** the response, if Tier 3 succeeds, has `tier: "tier3"` and the appropriate stream URL

#### Scenario: Definitive "not found" does not trigger fallback

- **WHEN** the resolver receives `{ "kind": "live_radio", "name": "Station Xyzzy" }`
- **AND** the station is unknown to the deterministic-URL list and the browser search yields no canonical station page
- **THEN** the response is HTTP 404 with body `{ "error": { "kind": "unknown_entity", "message": "..." } }`
- **AND** no tier fallback is attempted

#### Scenario: All tiers exhausted

- **WHEN** every applicable tier has been tried and failed for a content type the resolver supports
- **THEN** the response is HTTP 422 with body `{ "error": { "kind": "tier_exhausted", "message": "...", "tried": [{"tier":"tier1","reason":"..."},{"tier":"tier3","reason":"..."}] } }`
- **AND** each tried tier and its failure reason is enumerated in `tried`

### Requirement: VPN readiness pre-flight is internal to the resolver

The resolver SHALL gate Tier 2 and Tier 3 paths on Gluetun being connected (the resolver lives in Gluetun's netns, so this is an introspective check). The orchestrator SHALL NOT pre-flight `/health` against the resolver before calling `/resolve`; the resolver SHALL surface VPN unavailability as a typed error response.

#### Scenario: Gluetun is connected and Tier 2/3 proceeds

- **WHEN** the resolver receives a `/resolve` request requiring Tier 2 or Tier 3
- **AND** Gluetun's connectivity probe (HTTP geo-IP probe via the in-netns interface, cached for ~10s) reports `GB`
- **THEN** the resolver attempts the requested tier
- **AND** does not call back to the orchestrator for any health gate

#### Scenario: Gluetun is not connected and Tier 2/3 are blocked

- **WHEN** the resolver receives a `/resolve` request requiring Tier 2 or Tier 3
- **AND** the in-netns geo-IP probe fails or returns a non-`GB` country
- **THEN** the response is HTTP 503 with body `{ "error": { "kind": "vpn_unavailable", "message": "..." } }`
- **AND** Tier 1 (RSS) requests are still served (they do not require VPN)

#### Scenario: Browser is unavailable and Tier 3 is blocked

- **WHEN** the resolver receives a `/resolve` request that requires Tier 3
- **AND** the resolver's CDP connection to Chromium is not reachable (browser container down, CDP bridge broken)
- **THEN** the response is HTTP 503 with body `{ "error": { "kind": "browser_unavailable", "message": "..." } }`
- **AND** the resolver's `/health` reports `browser.running: false`

### Requirement: Resolved response shape is uniform and forward-compatible

The success response from `POST /resolve` SHALL match the schema:

```json
{
  "tier": "tier1" | "tier2" | "tier3",
  "title": string,
  "stream_url": string,
  "programme_id": string | null,
  "vpid": string | null,
  "expires_at": string | null
}
```

The error response SHALL match the schema:

```json
{
  "error": {
    "kind": "unknown_entity" | "tier_exhausted" | "vpn_unavailable" | "browser_unavailable" | "upstream_bad" | "validation",
    "message": string,
    "tried": [ { "tier": "tier1"|"tier2"|"tier3", "reason": string } ] | null
  }
}
```

HTTP status SHALL track the error kind: 400 for validation, 404 for unknown_entity, 422 for tier_exhausted, 502 for upstream_bad, 503 for vpn_unavailable / browser_unavailable, 200 for success.

#### Scenario: Validation errors return HTTP 400

- **WHEN** the resolver receives a `/resolve` body that is not valid JSON, is missing `kind` or `name`, or has an unknown `kind`
- **THEN** the response is HTTP 400 with `error.kind: "validation"`
- **AND** the message names the offending field

#### Scenario: Upstream bad data returns HTTP 502

- **WHEN** MediaSelector returns a 5xx, an empty media list, or a malformed body for a request the resolver expected to succeed
- **THEN** the response is HTTP 502 with `error.kind: "upstream_bad"`
- **AND** the message names the upstream (MediaSelector / RSS feed)

### Requirement: Orchestrator delegates all content resolution to the resolver

The orchestrator SHALL delegate every content-resolution operation to the resolver via `POST /resolve`. The orchestrator SHALL NOT contain Tier 1 RSS, Tier 2 MediaSelector, or browser-driving code. The orchestrator's `resolve` module SHALL be a thin HTTP client whose only job is to (a) translate MCP tool calls into `content_ref` shapes, (b) post them to the resolver, and (c) translate the response into the existing MCP envelope shape.

#### Scenario: Orchestrator has no MediaSelector, RSS, or CDP code

- **WHEN** an operator runs `git grep -n 'mediaselector\|MediaSelectorResponse\|tier1_rss\|tier3_browser' crates/radiobox-orchestrator/src/`
- **THEN** there are no matches for production code (only test files referencing the historical names are allowed if needed for migration assertions)
- **AND** the orchestrator's `Cargo.toml` no longer depends on XML/RSS-parsing crates that were only used for the deleted RSS path

#### Scenario: Orchestrator MCP envelope shape is unchanged for callers

- **WHEN** an MCP client calls `POST /mcp/tools/play_live_radio { "station": "radio4", "heard_text": "..." }`
- **THEN** the orchestrator posts `{ "kind": "live_radio", "name": "radio4" }` to the resolver
- **AND** maps the resolver response into the slice-5 envelope `{ ok, tool, result, error }` exactly as before
- **AND** existing MCP contract tests pass without shape changes

### Requirement: Resolver `/health` reports tier-level readiness

The resolver SHALL expose `GET /health` returning `{ resolver: { running, version }, vpn: { connected, detected_country, last_check }, browser: { running, reason }, session: { authenticated, email } }`. The endpoint SHALL return HTTP 200 even when individual subsystems are down. The orchestrator's MCP `/health` aggregator SHALL include this body in its `vm_service` field (or rename the field to `resolver` — orchestrator-side decision documented in design).

#### Scenario: Resolver `/health` reports the cumulative tier readiness

- **WHEN** an operator GETs `/health` on the resolver
- **THEN** the response includes `vpn.connected` (Tier 2/3 readiness), `browser.running` (Tier 3 readiness), and `session.authenticated` (exclusives readiness)
- **AND** the response is 200 even when one or more of those subsystems is down (the body describes the state)
- **AND** the response shape is byte-compatible with what the orchestrator's `/health` aggregation expects

### Requirement: `/resolve` is transitional — slice 7 demotes it

This requirement documents the expected lifecycle of the `/resolve` endpoint so that callers do not assume permanent stability. `/resolve` SHALL be the orchestrator-facing contract for the duration of slice 6. Slice 7 (resolver-owns-playback) SHALL demote `/resolve` to a debug-only endpoint and replace it with `/play { content_ref }` as the canonical entry point. The slice-7 spec change is OUT OF SCOPE for this delta.

#### Scenario: Endpoint is documented as transitional

- **WHEN** a developer reads the `content-resolution-service` spec
- **THEN** the spec explicitly states that `/resolve` returning a stream URL is a transitional contract
- **AND** the URL crossing the netns boundary is acknowledged as the trade-off slice 7 will retire

