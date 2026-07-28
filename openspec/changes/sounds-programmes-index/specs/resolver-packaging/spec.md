## ADDED Requirements

### Requirement: Resolver container mounts the programmes-index snapshot from the host

The resolver container SHALL mount the programmes-index snapshot file (`programmes-index-snapshot.json`) from a host path so the last good `/programmes` A–Z crawl survives container restarts (the unit's `ExecStartPre podman rm -f` destroys the writable layer on every start). The mount path inside the container SHALL match the path the resolver reads via the `RADIOBOX_PROGRAMMES_SNAPSHOT_PATH` env var (default `/app/programmes-index-snapshot.json`). Provisioning SHALL seed the host file as an empty file before the unit starts (so podman bind-mounts a file, not a directory); the seed SHALL be empty — not valid JSON — so a never-written snapshot is reported as `source: empty`, not as a 0-entry index.

Unlike the podcast catalog, which is one HTTP request to re-fetch, the programmes index is built from a crawl of roughly 523 `/programmes` A–Z pages. Losing it on every restart means every deploy re-triggers that full cold crawl, hammering the BBC from an IP already shared with the podcast-directory fetch and the Tier 3 browser search.

#### Scenario: Programmes index survives a restart with the crawl unavailable

- **WHEN** a prior resolver start crawled the `/programmes` A–Z index successfully (writing the snapshot through the mount)
- **AND** the resolver is restarted while `bbc.co.uk` is unreachable
- **THEN** startup logs report the index warmed from the prior snapshot with the full prior entry count
- **AND** the resolver does not re-trigger a full cold crawl before serving requests

#### Scenario: Virgin host reports an honest empty index and re-crawls in the background

- **WHEN** a freshly provisioned host starts the resolver with only the seeded-empty snapshot present
- **THEN** startup logs report `source: empty` for the programmes index — not `source: snapshot`
- **AND** the resolver schedules a fresh background crawl to populate it
