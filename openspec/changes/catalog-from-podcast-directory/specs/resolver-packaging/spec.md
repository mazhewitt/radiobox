# resolver-packaging (delta)

## ADDED Requirements

### Requirement: Resolver container mounts the catalog snapshot from the host

The resolver container SHALL mount the podcast catalog snapshot file (`catalog-snapshot.json`) from a host path so the last good directory fetch survives container restarts (the unit's `ExecStartPre podman rm -f` destroys the writable layer on every start). The mount path inside the container SHALL match the path the resolver reads via the `RADIOBOX_CATALOG_SNAPSHOT_PATH` env var (default `/app/catalog-snapshot.json`). Provisioning SHALL seed the host file as an empty file before the unit starts (so podman bind-mounts a file, not a directory); the seed SHALL be empty — not valid JSON — so a never-written snapshot is reported as `source: empty`, not as a 0-entry snapshot.

#### Scenario: Catalog snapshot survives a restart with the directory unreachable

- **WHEN** a prior resolver start fetched the podcast directory successfully (writing the snapshot through the mount)
- **AND** the resolver is restarted while `bbc.co.uk` is unreachable
- **THEN** startup logs `catalog loaded: <N> entries (source: snapshot)` with the full prior entry count
- **AND** search requests are served (no 404 on catalog grounds)

#### Scenario: Virgin host reports an honest empty catalog

- **WHEN** a freshly provisioned host starts the resolver with the directory unreachable and only the seeded-empty snapshot present
- **THEN** startup logs `catalog loaded: 0 entries (source: empty)` — not `source: snapshot`
