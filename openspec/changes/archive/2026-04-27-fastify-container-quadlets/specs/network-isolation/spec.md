## ADDED Requirements

### Requirement: Gluetun and bbc-tenancy services are Quadlet-managed `.container` units

The systemd units that manage the Gluetun container and any container joining its `bbc` network namespace SHALL have their source-of-truth as Podman Quadlet `.container` files installed under `/etc/containers/systemd/`. Hand-written `.service` wrappers around `podman run` SHALL NOT exist for any of these services. The Quadlet sources SHALL generate systemd units with their existing names (`radiobox-gluetun.service`, `radiobox-bbc-chromium.service`) so that journalctl filters, verifier probes, and operator restart commands continue to work unchanged.

#### Scenario: Quadlet sources are present after provisioning

- **WHEN** `deploy/satellite/setup.sh` has run successfully on the guest
- **THEN** `/etc/containers/systemd/radiobox-gluetun.container` exists with the canonical content from this repository
- **AND** `/etc/containers/systemd/radiobox-bbc-chromium.container` exists with the canonical content
- **AND** `systemctl cat radiobox-gluetun.service` and `systemctl cat radiobox-bbc-chromium.service` both report Quadlet-generator paths (typically `/run/systemd/generator/<name>.service`)

#### Scenario: Hand-written legacy `.service` files are removed

- **WHEN** `deploy/satellite/setup.sh` has run on a guest where `/etc/systemd/system/radiobox-gluetun.service` and/or `/etc/systemd/system/radiobox-bbc-chromium.service` previously existed
- **THEN** neither legacy file exists at those paths after provisioning
- **AND** the only source-of-truth for each unit is its Quadlet `.container` file
- **AND** `systemctl cat` resolves to the Quadlet-generated unit, not a hand-written wrapper

#### Scenario: Provisioning is idempotent for Quadlet sources

- **WHEN** `deploy/satellite/setup.sh` is re-run on a guest where both Quadlet sources are already canonical
- **THEN** the provisioner reports each source as already current (no rewrite)
- **AND** does not restart either unit
- **AND** the running containers' identities are unchanged

### Requirement: Gluetun port-map list includes the canonical 3000 entry

The Gluetun Quadlet source SHALL declare a port-publish for `127.0.0.1:3000:3000` alongside the existing `127.0.0.1:9222:9222`, so that any future `bbc`-resident service intending to publish a Fastify-equivalent listener back into root has a pre-declared bridge. The corresponding Gluetun firewall input port (`FIREWALL_INPUT_PORTS`) SHALL include `3000` alongside `9222`.

#### Scenario: Both port-maps are declared in the Quadlet source

- **WHEN** an operator inspects `/etc/containers/systemd/radiobox-gluetun.container`
- **THEN** the file contains a `PublishPort=127.0.0.1:9222:9222` directive
- **AND** the file contains a `PublishPort=127.0.0.1:3000:3000` directive
- **AND** the file's `EnvironmentFile=` or inline env declares `FIREWALL_INPUT_PORTS` as `9222,3000` (or equivalent comma-separated list)

#### Scenario: Loopback 3000 binding is reserved on root after start-up

- **WHEN** the Gluetun container is running
- **AND** an operator runs `ss -lntp` in root netns
- **THEN** loopback port 3000 is held by the Podman/conmon process for Gluetun (the port-publish is bound even when nothing inside `bbc` is listening on 3000 yet)
- **AND** this does not conflict with the Fastify container, which binds `0.0.0.0:3000` via `Network=host` rather than via the Gluetun port-map
