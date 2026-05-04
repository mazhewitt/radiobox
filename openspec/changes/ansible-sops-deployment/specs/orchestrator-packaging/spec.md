## MODIFIED Requirements

### Requirement: Orchestrator runs in a Podman container built from this repository

The Rust orchestrator binary SHALL run inside a Podman container produced by `crates/radiobox-orchestrator/Containerfile`. The image SHALL remain a minimal runtime image containing the `radiobox` binary and its required runtime dependencies. The canonical deployment flow SHALL build or reuse the arm64 image on the control machine, package it as an archive, load it into the target's local Podman image store, and keep a deterministic local image ref for the Quadlet to run.

#### Scenario: Image is built and loaded on the guest
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` and the orchestrator image changed
- **THEN** a deterministic arm64 orchestrator image is built or selected on the control machine
- **AND** the image archive is copied to the target and loaded into Podman
- **AND** the orchestrator Quadlet references that loaded local image tag

#### Scenario: Image build is skipped if the deterministic tag already exists locally
- **WHEN** an operator re-runs the update flow with no orchestrator source changes and the deterministic orchestrator image already exists on the control machine
- **THEN** the flow reuses the existing local build artefact
- **AND** still ensures the target has the image when needed

### Requirement: Orchestrator is managed by a Quadlet `.container` unit

The orchestrator container SHALL be lifecycle-managed by a Quadlet `.container` unit installed at `/etc/containers/systemd/radiobox-orchestrator.container`. The Quadlet source SHALL generate a systemd unit named `radiobox-orchestrator.service`. The canonical deployment automation flow SHALL install that Quadlet source, render `/etc/radiobox/orchestrator.env` from inventory vars and secrets, run `systemctl daemon-reload`, and `systemctl enable --now radiobox-orchestrator.service`.

#### Scenario: Quadlet source is present and unit is generated
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` successfully
- **THEN** `/etc/containers/systemd/radiobox-orchestrator.container` exists with the canonical repository content
- **AND** `/etc/radiobox/orchestrator.env` exists with the rendered target-specific configuration
- **AND** `systemctl cat radiobox-orchestrator.service` reports the unit was generated from that Quadlet source
- **AND** `systemctl is-active radiobox-orchestrator.service` reports `active`

#### Scenario: Deployment is idempotent for the orchestrator Quadlet
- **WHEN** an operator re-runs the update playbook on a guest where the orchestrator Quadlet source, env file, and image inputs are already canonical
- **THEN** the flow reports no change for the orchestrator deployment tasks
- **AND** does not restart `radiobox-orchestrator.service`
- **AND** the running container identity is unchanged

## REMOVED Requirements

### Requirement: deploy/push-orchestrator.sh is the dev-loop upgrade path
**Reason**: The canonical orchestrator deployment path moves to the inventory-driven Ansible update flow so image delivery, env rendering, and service restart semantics are handled consistently with the rest of the stack.
**Migration**: Use `ansible-playbook deploy/ansible/update.yml --limit <host-or-group>` for canonical orchestrator deployment. `deploy/push-orchestrator.sh` may remain as an optional developer fast path but is no longer the required operator interface.

## ADDED Requirements

### Requirement: Ansible update flow is the canonical orchestrator deployment path

The repository SHALL ship an Ansible update flow under `deploy/ansible/` that is the canonical path for deploying orchestrator changes. The flow SHALL render `/etc/radiobox/orchestrator.env`, transfer and load the orchestrator image archive when needed, and restart `radiobox-orchestrator.service` only when orchestrator-specific inputs changed.

#### Scenario: Orchestrator-specific change restarts orchestrator
- **WHEN** an operator changes only orchestrator-specific vars, secrets, Quadlet content, or image inputs and runs the update playbook
- **THEN** the flow restarts `radiobox-orchestrator.service`
- **AND** unrelated services keep their existing running identity

#### Scenario: No orchestrator change leaves the service untouched
- **WHEN** an operator runs the update playbook with no orchestrator-specific changes
- **THEN** the flow does not restart `radiobox-orchestrator.service`
- **AND** the existing orchestrator container identity is preserved