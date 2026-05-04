## MODIFIED Requirements

### Requirement: Resolver runs in a Podman container built from this repository

The unified resolver service SHALL run inside a Podman container produced by `resolver/Containerfile`. The image SHALL bundle the built `dist/` plus production `node_modules` and any runtime config the resolver reads. The image SHALL NOT include Chromium or the Rust orchestrator binary. The canonical deployment flow SHALL build or reuse the arm64 image on the control machine, package it as an archive, load it into the target's local Podman image store, and keep a deterministic local image ref for the Quadlet to run.

#### Scenario: Image is built and loaded on the guest
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` and the resolver image changed
- **THEN** a deterministic arm64 resolver image is built or selected on the control machine
- **AND** the image archive is copied to the target and loaded into Podman
- **AND** the resolver Quadlet references the loaded local image tag

#### Scenario: Image build is skipped if the deterministic tag already exists locally
- **WHEN** an operator re-runs the update flow on the same day with no resolver source changes and the deterministic resolver image already exists on the control machine
- **THEN** the flow reuses the existing local build artefact
- **AND** still ensures the target has the image when needed

### Requirement: Resolver is managed by a Quadlet `.container` unit

The resolver container SHALL be lifecycle-managed by a Quadlet `.container` unit installed at `/etc/containers/systemd/radiobox-resolver.container`. The Quadlet source SHALL generate a systemd unit named `radiobox-resolver.service`. The canonical deployment automation flow SHALL install that Quadlet source, render `/etc/radiobox/resolver.env` from inventory vars and secrets, run `systemctl daemon-reload`, and `systemctl enable --now radiobox-resolver.service`.

#### Scenario: Quadlet source is present and unit is generated
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` successfully
- **THEN** `/etc/containers/systemd/radiobox-resolver.container` exists with the canonical repository content
- **AND** `/etc/radiobox/resolver.env` exists with the rendered target-specific configuration
- **AND** `systemctl cat radiobox-resolver.service` reports the unit was generated from that Quadlet source
- **AND** `systemctl is-active radiobox-resolver.service` reports `active`

#### Scenario: Deployment is idempotent for the resolver Quadlet
- **WHEN** an operator re-runs the update playbook on a guest where the resolver Quadlet source, env file, and image inputs are already canonical
- **THEN** the flow reports no change for the resolver deployment tasks
- **AND** does not restart `radiobox-resolver.service`
- **AND** the running container identity is unchanged

## REMOVED Requirements

### Requirement: deploy/push-resolver.sh is the dev-loop upgrade path
**Reason**: The canonical resolver deployment path moves to the inventory-driven Ansible update flow so whole-host convergence, secrets, and service-scoped restarts are managed in one place.
**Migration**: Use `ansible-playbook deploy/ansible/update.yml --limit <host-or-group>` for canonical resolver deployment. `deploy/push-resolver.sh` may remain as an optional developer fast path but is no longer the required operator interface.

## ADDED Requirements

### Requirement: Ansible update flow is the canonical resolver deployment path

The repository SHALL ship an Ansible update flow under `deploy/ansible/` that is the canonical path for deploying resolver changes. The flow SHALL render `/etc/radiobox/resolver.env`, transfer and load the resolver image archive when needed, and restart `radiobox-resolver.service` only when resolver-specific inputs changed.

#### Scenario: Resolver-specific change restarts resolver
- **WHEN** an operator changes only resolver-specific vars, secrets, Quadlet content, or image inputs and runs the update playbook
- **THEN** the flow restarts `radiobox-resolver.service`
- **AND** unrelated services keep their existing running identity

#### Scenario: No resolver change leaves the service untouched
- **WHEN** an operator runs the update playbook with no resolver-specific changes
- **THEN** the flow does not restart `radiobox-resolver.service`
- **AND** the existing resolver container identity is preserved