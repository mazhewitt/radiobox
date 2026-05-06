## ADDED / MODIFIED Requirements

Note: The "Curated catalog source is a YAML-driven RSS-warmed cache" requirement and updates to "Podcast name resolution" have been merged into the canonical spec. This delta documents the changes applied.

### (Already merged) Requirement: Curated catalog source is a YAML-driven RSS-warmed cache

The curated catalog SHALL be sourced from a YAML file shipped with the resolver listing BBC programme IDs the operator wants in the Tier 1 fast path. The resolver SHALL refresh each entry's brand title and latest-episode VPID from the corresponding `https://podcasts.files.bbci.co.uk/<programme_id>.rss` feed on startup and on a recurring 1-hour interval. The cache SHALL live in memory inside the resolver process and SHALL be the only source consulted by the merged on-demand path's Tier 1 leg.

#### Scenario: YAML PIDs are warmed at startup before the listener binds

- **WHEN** the resolver process starts
- **THEN** the resolver SHALL read `resolver/podcasts.yaml`, fetch the RSS feed for every listed programme ID in parallel, and populate the in-memory catalog before the HTTP listener begins accepting traffic
- **AND** each cached entry SHALL include the canonical brand title from the RSS `<title>` element, the latest episode VPID, the latest episode title, and a `fetched_at` timestamp

#### Scenario: Periodic refresh updates the cache

- **WHEN** the resolver has been running for an hour since the last refresh
- **THEN** the refresher SHALL re-fetch the RSS feed for every YAML entry in parallel
- **AND** SHALL update the cached entry on a successful response
- **AND** SHALL leave the existing cached entry in place on a failure (transient or permanent)

#### Scenario: A YAML PID with no RSS feed is excluded from the cache

- **WHEN** the resolver warms a YAML entry whose RSS feed returns a non-2xx response or fails to parse on the very first fetch
- **THEN** the resolver SHALL log a single WARN line identifying the programme ID and the error
- **AND** the entry SHALL NOT appear in the in-memory cache for that process lifetime
- **AND** the Tier 1 leg of the merged path SHALL behave as if the entry were not in the YAML

#### Scenario: Whole-tick failure preserves the existing cache

- **WHEN** every entry's refresh fails on a single tick (e.g. BBC unreachable)
- **THEN** the existing cache contents SHALL be preserved unchanged
- **AND** the resolver SHALL continue to short-circuit on cached entries
- **AND** the next tick SHALL retry on the regular schedule

#### Scenario: A malformed YAML PID fails resolver startup

- **WHEN** an entry in `podcasts.yaml` does not match the canonical BBC programme ID regex `^b[0-9a-z]{7}$`
- **THEN** resolver startup SHALL fail loudly with an error identifying the offending entry
- **AND** the HTTP listener SHALL NOT begin accepting traffic

## MODIFIED Requirements

### Requirement: Podcast name resolution

The merged on-demand path's Tier 1 leg SHALL match the heard name against the **canonical brand title learned from each cached YAML entry's RSS feed**, using the same normalised token-overlap scoring (`scoreTitle`) that the merged path applies to Tier 3 candidates. Short-circuit eligibility SHALL be governed by the existing `HIGH_CONFIDENCE` threshold; an entry whose title scores at or above the threshold against the heard name is eligible to short-circuit Tier 3. The catalog SHALL NOT carry alias lists. The catalog SHALL NOT carry PID-self-mapping pass-through entries; a canonical BBC programme ID supplied as the `name` argument SHALL be detected by regex (`^b[0-9a-z]{7}$`) at the call site.

#### Scenario: Heard name matches a cached brand title strongly enough to short-circuit

- **WHEN** the user runs `radiobox play audio in-our-time` (or utters "play in our time")
- **AND** the YAML lists `b006qykl` and the cache holds an entry with brand title "In Our Time"
- **THEN** `scoreTitle("in our time", "In Our Time")` returns at least `HIGH_CONFIDENCE`
- **AND** the Tier 1 leg returns the cached candidate
- **AND** the merged path short-circuits Tier 3

#### Scenario: Heard name does not match any cached title strongly enough

- **WHEN** the user utters a name that no cached brand title scores against at or above `HIGH_CONFIDENCE`
- **THEN** the Tier 1 leg contributes no candidate to the merged set
- **AND** the merged path proceeds with whatever Tier 3 returns
- **AND** the resolver SHALL NOT 404 solely on the basis of a Tier 1 miss

#### Scenario: A canonical PID is accepted as a name

- **WHEN** the user runs `radiobox play audio b006qykl`
- **THEN** the resolver recognises the input as a canonical programme ID by regex
- **AND** does NOT depend on a self-mapping catalog entry to do so

### Requirement: Live resolver integration tests for Tier 1 podcast RSS resolution

The resolver live integration test suite SHALL verify that a known YAML-listed brand resolves via the Tier 1 fast path within the unified `kind: "audio"` resolve contract.

#### Scenario: Play known YAML brand via Tier 1 short-circuit

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "in our time" }` to `/play`
- **AND** `b006qykl` is listed in `resolver/podcasts.yaml`
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` and `state: "playing"`
- **AND** the response SHALL reference programme ID `b006qykl`
- **AND** the resolver log SHALL include `rank_path_pre: "catalog_short_circuit"`

#### Scenario: Unknown audio name returns 404

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "nonexistent-show-12345" }` to `/play`
- **THEN** the responder SHALL return HTTP 404
- **AND** the error SHALL have `kind: "unknown_entity"`

