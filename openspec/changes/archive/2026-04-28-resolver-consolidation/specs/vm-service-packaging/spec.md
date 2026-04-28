## REMOVED Requirements

### Requirement: Fastify control side runs in a Podman container built from this repository

**Reason**: The Fastify control surface, the Tier 1/2 logic, and the browser driver are consolidated into the unified resolver service. Packaging requirements for the merged service live in the new `resolver-packaging` capability.

**Migration**: Operators re-run `deploy/satellite/setup.sh`, which removes the legacy `radiobox-vm-service.{container,service}` and `localhost/radiobox-vm-service:*` image and installs `radiobox-resolver.{container,service}` in their place. No data migration is needed beyond preserving `bbc-storage-state.json` (handled by the provisioner).

### Requirement: Fastify is managed by a Quadlet `.container` unit

**Reason**: Superseded by the resolver Quadlet unit at `/etc/containers/systemd/radiobox-resolver.container`.

**Migration**: The provisioner removes the legacy Quadlet source and `systemctl daemon-reload`s before installing the resolver Quadlet.

### Requirement: Fastify container shares the host network namespace

**Reason**: Inverted by this slice — the consolidated service joins Gluetun's `bbc` netns (`Network=container:radiobox-gluetun`) so MediaSelector calls, browser navigation, and BBC ID session all share one egress path. The HTTP listener is exposed back into root via Gluetun's pre-existing `127.0.0.1:3000:3000` port-map.

**Migration**: The orchestrator continues to call `http://127.0.0.1:3000/...` from root loopback unchanged; the network shape is invisible to it.

### Requirement: Fastify container mounts the BBC storage state from the host

**Reason**: Same requirement, restated under `resolver-packaging` with the new mount target.

**Migration**: The host path for `bbc-storage-state.json` is preserved across the provisioner upgrade so the authenticated session survives.

### Requirement: Fastify container reads its environment from a host-mounted env file

**Reason**: Same requirement, restated under `resolver-packaging` with the env-file path renamed from `/etc/radiobox/vm-service.env` to `/etc/radiobox/resolver.env`.

**Migration**: The provisioner copies the existing env values into the new path during the upgrade, then removes the old file.

### Requirement: deploy/vm/deploy.sh upgrades the Fastify container in place

**Reason**: `deploy/vm/deploy.sh` is renamed `deploy/push-resolver.sh` to match the slice-5 `deploy/push-orchestrator.sh` shape; its responsibilities are unchanged but it now targets the resolver image and unit.

**Migration**: Operators replace `deploy/vm/deploy.sh` with `deploy/push-resolver.sh` in their dev workflow. The README is updated.

### Requirement: Restarts leave no orphan processes or containers

**Reason**: Same requirement, restated under `resolver-packaging` for `radiobox-resolver.service`.

**Migration**: None — the requirement is preserved verbatim in the new capability.

## ADDED Requirements

### Requirement: Capability retained only for archive lineage

The `vm-service-packaging` capability SHALL remain as a historical stub after resolver-consolidation is archived. New packaging requirements for the service formerly known as vm-service MUST be added under `resolver-packaging`, not here.

#### Scenario: Reader follows the superseded capability to its replacement

- **WHEN** a contributor reads `openspec/specs/vm-service-packaging/spec.md`
- **THEN** they are told that the capability is superseded by `resolver-packaging`
- **AND** they are directed to add or modify packaging requirements in `resolver-packaging` instead of reviving `vm-service-packaging`
