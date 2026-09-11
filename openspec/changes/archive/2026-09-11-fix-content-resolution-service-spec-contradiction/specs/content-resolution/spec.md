## MODIFIED Requirements

### Requirement: Orchestrator delegates all content resolution to the resolver

The orchestrator SHALL delegate every content-resolution operation (live radio, podcast, on-demand) to the resolver over its canonical surface: `POST /resolve/candidates` and `POST /resolve/chosen` for resolution, `POST /play` and `POST /play/chosen` for resolve-and-play (specified in `content-resolution-service`). The orchestrator SHALL NOT contain Tier 1 RSS, Tier 2 MediaSelector, Tier 3 browser-driving code, BBC ID cookies, or tier-selection logic, and SHALL NOT post `content_ref` bodies to `POST /resolve` on any user-facing path. The orchestrator's job in the resolution pipeline is to translate tool inputs into the resolver's request shapes, post them, rank the returned candidates and reach the play/ask/refuse verdict (see "On-demand candidate extraction and ranking" and "On-demand resolution produces one verdict, and confirms the no-opinion paths"), and translate the resolver's responses into the MCP envelope.

#### Scenario: Orchestrator has no resolution-tier code

- **WHEN** an operator inspects `crates/radiobox-orchestrator/src/`
- **THEN** there are no `tier1_rss.rs`, `tier2_api.rs`, or `tier3_browser.rs` files in production paths
- **AND** the orchestrator's resolution code is an HTTP client under `resolve/` targeting `${RESOLVER_URL}/resolve/candidates`, `/resolve/chosen`, `/play` and `/play/chosen` — not `${RESOLVER_URL}/resolve`

#### Scenario: MCP envelope shape is unchanged

- **WHEN** an MCP client calls `POST /mcp/tools/play_live_radio { "station": "radio4", "heard_text": "..." }`
- **THEN** the orchestrator posts `{ "kind": "live_radio", "name": "radio4" }` to the resolver's `POST /play`
- **AND** maps the resolver response into the slice-5 envelope `{ ok, tool, result, error }` with the same fields the slice-5 contract test asserts

#### Scenario: Resolver-unreachable surfaces as a typed error

- **WHEN** the orchestrator's HTTP call to the resolver times out, connect-refuses, or returns a non-2xx body that doesn't match the documented error schema
- **THEN** the orchestrator's MCP envelope reports `ok: false` with `error.kind: "resolver_unreachable"` (HTTP 503) for connection-level failures
- **OR** maps the resolver's typed error (`unknown_entity`, `tier_exhausted`, `vpn_unavailable`, `browser_unavailable`, `upstream_bad`, `validation`) into the corresponding MCP envelope kind
