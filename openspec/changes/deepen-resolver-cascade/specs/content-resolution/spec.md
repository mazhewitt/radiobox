## ADDED Requirements

### Requirement: Resolver emits tier cascade spans uniformly across all entry points

The resolver SHALL emit one `resolver.tier1`, one `resolver.tier2`, and one `resolver.tier3` span for every cascade entry, regardless of which HTTP endpoint initiated it (`POST /resolve`, `POST /resolve/chosen`, `POST /resolve/candidates`, `POST /play`). Each span SHALL carry an `outcome` attribute equal to `"win"`, `"miss"`, or `"skip"`. Skipped spans SHALL additionally carry a `skip_reason` attribute identifying why the tier was bypassed (for example `"live_radio"` when Tier 1 is skipped for a live-radio request, `"tier1_path"` when Tier 2/3 are skipped because Tier 1 succeeded, `"vpn_unavailable"` when Tier 2/3 are skipped because VPN is not UK).

This requirement fixes the prior implicit behaviour where `POST /play` emitted these spans but `POST /resolve*` did not, leaving the latter endpoints invisible in tracing.

#### Scenario: Live-radio resolve emits all three tier spans

- **WHEN** the resolver receives `POST /resolve { kind: "live_radio", name: "Radio 4" }`
- **AND** Tier 2 succeeds with a deterministic DASH URL
- **THEN** the resolver emits exactly one `resolver.tier1` span with `outcome: "skip"` and `skip_reason: "live_radio"`
- **AND** exactly one `resolver.tier2` span with `outcome: "win"`
- **AND** exactly one `resolver.tier3` span with `outcome: "skip"` and `skip_reason: "live_radio_no_tier3"`

#### Scenario: Candidate-list endpoint emits cascade spans for the search step

- **WHEN** the resolver receives `POST /resolve/candidates { name: "Desert Island Discs" }`
- **THEN** the resolver emits exactly one `resolver.tier1` span: `outcome: "win"` if the merged-search result includes at least one Tier 1 candidate, otherwise `outcome: "miss"`
- **AND** exactly one `resolver.tier3` span: `outcome: "skip"` with `skip_reason: "catalog_short_circuit"` when Tier 3 was bypassed by the deterministic-clear short-circuit; `outcome: "win"` if Tier 3 returned at least one candidate; otherwise `outcome: "miss"`
- **AND** exactly one `resolver.tier2` span with `outcome: "skip"` and `skip_reason: "search_only"` because the candidate-list path never calls MediaSelector

#### Scenario: Tier 3 candidate failure emits a tier_exhausted-traceable span sequence

- **WHEN** the orchestrator submits a Tier 3 candidate via `POST /resolve/chosen`
- **AND** the VPID extraction succeeds but Tier 2 MediaSelector returns `selectionunavailable`
- **THEN** the resolver emits `resolver.tier1` with `outcome: "skip"` and `skip_reason: "tier3_candidate"`
- **AND** `resolver.tier3` with `outcome: "win"` (VPID extracted)
- **AND** `resolver.tier2` with `outcome: "miss"`
- **AND** the response is HTTP 422 with `error.kind: "tier_exhausted"`

### Requirement: Resolver exposes a single in-process module owning the cascade

The resolver service SHALL implement its tier cascade as a single in-process module with a small interface (`resolveContent(query)` plus `searchAudio(name)`) consumed by every cascade-using route handler. Route handlers SHALL NOT re-implement tier ordering, VPN gating, browser readiness gating, candidate scoring, or MediaSelector dispatch — they SHALL delegate to the module and format the response.

This requirement reflects the structural deepening that brings the implementation into alignment with the existing tier-cascade vocabulary used throughout this spec.

#### Scenario: Both /play and /resolve invoke the same cascade

- **WHEN** `POST /play { kind: "audio", name: "Desert Island Discs" }` and `POST /resolve { kind: "audio", name: "Desert Island Discs" }` are issued against the same resolver instance with the same warm catalog
- **THEN** both requests pass through the identical cascade implementation
- **AND** both emit byte-identical `resolver.tier*` span sequences (up to the playback-specific outer spans wrapping `/play`)
- **AND** any disagreement between the two paths in tier selection, candidate scoring, or fallback semantics is impossible by construction
