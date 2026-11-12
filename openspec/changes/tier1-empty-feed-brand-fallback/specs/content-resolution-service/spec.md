## MODIFIED Requirements

### Requirement: Tier ordering and fallback are owned by the resolver

The resolver SHALL implement the same tier ordering and fallback semantics that previously lived in `crates/radiobox-orchestrator/src/resolve.rs`: live radio tries Tier 2 then falls back to Tier 3; podcasts try Tier 1 then fall back to Tier 3; on-demand uses Tier 3 metadata then Tier 2 media-selector. Network/proxy failures fall back to the next tier; definitive "not found" responses do NOT fall back, with one exception: a catalog-listed `tier1` candidate whose RSS feed is empty or missing, on a request without an `episode_pid`, falls back to its Sounds brand on Tier 3 (see "Empty or missing Tier 1 feed falls back to the Sounds brand" in `content-resolution`). The resolver SHALL log every tier transition with a structured reason line so that orchestrator-side debugging does not require resolver shell access.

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
