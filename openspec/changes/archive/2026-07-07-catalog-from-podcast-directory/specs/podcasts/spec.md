## ADDED Requirements

### Requirement: Catalog source is the BBC podcast directory

The Tier 1 catalog SHALL be sourced from the BBC podcast directory at `https://www.bbc.co.uk/podcasts.json`, fetched once at resolver startup and re-fetched when the held copy is older than 24 hours. Each catalog entry SHALL carry the programme ID (`shortTitle`), canonical title, RSS feed URL, network ID, and last-publish date taken directly from the directory; the resolver SHALL NOT fetch per-entry RSS feeds to build the catalog. The catalog SHALL live in memory inside the resolver process and SHALL be the only source consulted by the merged on-demand path's Tier 1 leg.

#### Scenario: Directory is loaded at startup before the listener binds

- **WHEN** the resolver process starts
- **THEN** the resolver SHALL fetch the directory JSON (with a bounded timeout) and populate the in-memory catalog before the HTTP listener begins accepting traffic
- **AND** SHALL log the resulting entry count and the source used (`network`, `snapshot`, or `empty`)

#### Scenario: Successful fetch persists a snapshot

- **WHEN** a directory fetch succeeds
- **THEN** the resolver SHALL write the raw directory JSON to the configured snapshot path, best-effort
- **AND** a snapshot write failure SHALL log a warning and SHALL NOT affect the in-memory catalog

#### Scenario: Startup fetch failure falls back to the snapshot

- **WHEN** the startup directory fetch fails
- **AND** a previously persisted snapshot exists
- **THEN** the resolver SHALL populate the catalog from the snapshot
- **AND** the HTTP listener SHALL bind normally

#### Scenario: No network and no snapshot degrades to Tier 3, not failure

- **WHEN** the startup directory fetch fails
- **AND** no snapshot exists
- **THEN** the resolver SHALL log a single WARN and start with an empty catalog
- **AND** startup SHALL NOT fail on catalog grounds
- **AND** on-demand requests SHALL continue to resolve via the Tier 3 leg of the merged path

#### Scenario: Periodic refresh is daily and failure-tolerant

- **WHEN** the recurring refresh tick fires and the held directory copy is older than 24 hours
- **THEN** the resolver SHALL re-fetch the directory and replace the in-memory catalog on success
- **AND** a fetch failure SHALL preserve the existing in-memory catalog unchanged and retry on a later tick

#### Scenario: Malformed directory entries are skipped, not fatal

- **WHEN** a fetched directory contains entries missing a title or feed URL
- **THEN** the resolver SHALL exclude those entries from the catalog
- **AND** SHALL log the count of skipped entries
- **AND** SHALL load all well-formed entries normally

## MODIFIED Requirements

### Requirement: Podcast name resolution

The merged on-demand path's Tier 1 leg SHALL match the heard name against the canonical titles of all directory catalog entries, using the same normalised token-overlap scoring (`scoreTitle`) that the merged path applies to Tier 3 candidates. Short-circuit eligibility SHALL be governed by the existing `HIGH_CONFIDENCE` threshold. When two entries' titles score equally, the entry with the most recent last-publish date SHALL win. When no entry reaches `HIGH_CONFIDENCE` by token overlap, a phonetic pass (Double Metaphone over precomputed title encodings) MAY contribute at most one additional candidate to the merged set; a phonetic-only match SHALL score below `HIGH_CONFIDENCE` and SHALL NOT short-circuit Tier 3. The catalog SHALL NOT carry alias lists. A canonical BBC programme ID supplied as the `name` argument SHALL be detected by regex (`^b[0-9a-z]{7}$`) at the call site.

#### Scenario: Heard name matches a directory title strongly enough to short-circuit

- **WHEN** the user utters "play more or less"
- **AND** the directory catalog holds an entry titled "More or Less"
- **THEN** `scoreTitle("more or less", "More or Less")` returns at least `HIGH_CONFIDENCE`
- **AND** the Tier 1 leg returns that entry as the candidate
- **AND** the merged path short-circuits Tier 3

#### Scenario: Duplicate titles tie-break on freshness

- **WHEN** the heard name scores equally against two catalog entries with the same title (e.g. the Radio 4 and World Service editions of "More or Less")
- **THEN** the Tier 1 leg SHALL return the entry with the most recent last-publish date

#### Scenario: Phonetic near-miss surfaces a candidate without short-circuiting

- **WHEN** the user's heard name (e.g. a misheard "moral less") scores below `HIGH_CONFIDENCE` against every catalog title by token overlap
- **AND** its Double Metaphone encoding matches a catalog title's encoding
- **THEN** the Tier 1 leg SHALL contribute that entry to the merged candidate set with a score below `HIGH_CONFIDENCE`
- **AND** the merged path SHALL NOT short-circuit Tier 3 on that candidate

#### Scenario: Heard name does not match any catalog title strongly enough

- **WHEN** the user utters a name that no catalog title scores against at or above `HIGH_CONFIDENCE` and no phonetic match exists
- **THEN** the Tier 1 leg contributes no candidate to the merged set
- **AND** the merged path proceeds with whatever Tier 3 returns
- **AND** the resolver SHALL NOT 404 solely on the basis of a Tier 1 miss

#### Scenario: A canonical PID is accepted as a name

- **WHEN** the user runs `radiobox play audio b006qykl`
- **THEN** the resolver recognises the input as a canonical programme ID by regex
- **AND** does NOT depend on a catalog entry to do so

### Requirement: Live resolver integration tests for Tier 1 podcast RSS resolution

The resolver live integration test suite SHALL verify that a directory-listed brand resolves via the Tier 1 fast path within the unified `kind: "audio"` resolve contract.

#### Scenario: Play directory-listed brand via Tier 1 short-circuit

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "in our time" }` to `/play`
- **AND** "In Our Time" is present in the directory catalog
- **THEN** the responder SHALL return HTTP 200
- **AND** the response SHALL include `source: "tier1"` and `state: "playing"`
- **AND** the resolver log SHALL include `rank_path_pre: "catalog_short_circuit"`

#### Scenario: Unknown audio name returns 404

- **WHEN** the resolver live integration POSTs `{ kind: "audio", name: "nonexistent-show-12345" }` to `/play`
- **THEN** the responder SHALL return HTTP 404
- **AND** the error SHALL have `kind: "unknown_entity"`

## REMOVED Requirements

### Requirement: Curated catalog source is a YAML-driven RSS-warmed cache

**Reason**: The catalog source is now the BBC podcast directory (see the ADDED requirement above). `resolver/podcasts.yaml`, its startup PID validation, the per-entry RSS warm, and the cached latest-episode fields are all removed; the play path fetches RSS at play time and never consumed the cached episode metadata.

**Migration**: All four YAML-pinned brands are present in the directory and continue to resolve via Tier 1 unchanged.
