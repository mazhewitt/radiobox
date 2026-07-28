## MODIFIED Requirements

### Requirement: Catalog source is the BBC podcast directory

The Tier 1 **RSS-backed** catalog SHALL be sourced from the BBC podcast directory at `https://www.bbc.co.uk/podcasts.json`, fetched once at resolver startup and re-fetched when the held copy is older than 24 hours. Each catalog entry SHALL carry the programme ID (`shortTitle`), canonical title, RSS feed URL, network ID, and last-publish date taken directly from the directory; the resolver SHALL NOT fetch per-entry RSS feeds to build the catalog. The catalog SHALL live in memory inside the resolver process and SHALL be the only source of **RSS-playable** Tier 1 candidates: membership of this catalog is the claim that a feed exists for the entry, so no other index may add entries to it. Titles the directory does not carry MAY still be matched by the separate `/programmes` A–Z index (see "A supplementary programmes index sourced from the /programmes A–Z player slice" in `content-resolution`), but a match there is NOT a Tier 1 candidate: it carries `source: "tier3"`, plays via brand→episode resolution rather than RSS, and is excluded from `tier1_count` and from the Tier 1 short-circuit.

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

#### Scenario: The A–Z index does not enter the directory catalog

- **WHEN** the `/programmes` A–Z index is built and refreshed
- **THEN** no entry from it is added to the podcast directory catalog
- **AND** the directory catalog's entry count is unchanged by it
