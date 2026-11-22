## MODIFIED Requirements

### Requirement: Tier ordering and fallback are owned by the resolver

The resolver SHALL implement the same tier ordering and fallback semantics that previously lived in `crates/radiobox-orchestrator/src/resolve.rs`: live radio tries Tier 2 only, with no Tier 3 fallback (a Tier 2 failure is `tier_exhausted`); podcasts try Tier 1 then fall back to Tier 3; on-demand uses Tier 3 metadata then Tier 2 media-selector. Network/proxy failures fall back to the next tier, except for live radio; definitive "not found" responses do NOT fall back, with one exception: a catalog-listed `tier1` candidate whose RSS feed is empty or missing, on a request without an `episode_pid`, falls back to its Sounds brand on Tier 3 (see "Empty or missing Tier 1 feed falls back to the Sounds brand" in `content-resolution`). The resolver SHALL log every tier transition with a structured reason line so that orchestrator-side debugging does not require resolver shell access.

#### Scenario: Tier 2 failure for live radio does not fall back to Tier 3

- **WHEN** the resolver's Tier 2 live-radio step fails for a known station (network error, geo-block, or an unexpected MediaSelector or manifest response)
- **THEN** the resolver does NOT attempt a browser-driven Tier 3 resolution: the `resolver.tier3` span is emitted with `outcome: "skip"` and `skip_reason: "live_radio_no_tier3"`
- **AND** the response is HTTP 422 with `error.kind: "tier_exhausted"` and the Tier 2 failure reason recorded in `tried`
- **AND** the only retry is `/play`'s one-shot fallback to the international (WW) feed after a UK play chosen on the readiness-timeout rule fails

#### Scenario: Definitive "not found" does not trigger fallback

- **WHEN** the resolver receives `{ "kind": "live_radio", "name": "Station Xyzzy" }`
- **AND** the station is not in the resolver's station list
- **THEN** the response is HTTP 404 with body `{ "error": { "kind": "unknown_entity", "message": "..." } }`
- **AND** no tier is attempted and no browser search is made

#### Scenario: All tiers exhausted

- **WHEN** every applicable tier has been tried and failed for a content type the resolver supports
- **THEN** the response is HTTP 422 with body `{ "error": { "kind": "tier_exhausted", "message": "...", "tried": [{"tier":"tier1","reason":"..."},{"tier":"tier3","reason":"..."}] } }`
- **AND** each tried tier and its failure reason is enumerated in `tried`
