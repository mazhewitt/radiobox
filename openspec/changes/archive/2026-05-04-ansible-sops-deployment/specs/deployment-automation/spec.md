## ADDED Requirements

### Requirement: Deployment automation is inventory-driven across VM and Pi targets

The deployment system SHALL define a single Ansible inventory rooted at `deploy/ansible/inventory/` with target groups `laptop_vms`, `ci_vms`, and `pi`. Group vars SHALL hold shared non-secret defaults; host vars SHALL hold per-host overrides. The canonical bootstrap, update, and verify entrypoints SHALL target a host or group through that inventory instead of requiring edits to `resolver/.env` or other shared repo-local env files.

#### Scenario: Inventory declares the supported target groups
- **WHEN** an operator inspects `deploy/ansible/inventory/hosts.yml`
- **THEN** it defines `laptop_vms`, `ci_vms`, and `pi` groups
- **AND** each target host belongs to one of those groups
- **AND** shared defaults live in group vars while per-host differences live in host vars

#### Scenario: Operator targets one group without editing a shared env file
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit laptop_vms`
- **THEN** the playbook resolves target addresses, image tags, and configuration from the inventory tree
- **AND** the operator does not need to edit `resolver/.env` to select the deployment target

### Requirement: Deployment secrets are managed with SOPS and `age`

Deployment secrets SHALL be stored in SOPS-encrypted files under `deploy/ansible/inventory/` using `age` recipients. Decryption SHALL happen only on the control machine. The canonical playbooks SHALL render target-local env files under `/etc/radiobox/` with `0640` permissions, and no target SHALL require the `age` private key to run.

#### Scenario: Encrypted secrets render into target env files
- **WHEN** an operator runs the bootstrap or update playbook with access to the `age` private key
- **THEN** the playbook decrypts the relevant SOPS files on the control machine
- **AND** renders `/etc/radiobox/gluetun.env`, `/etc/radiobox/resolver.env`, `/etc/radiobox/orchestrator.env`, and any other required service env files on the target
- **AND** those files are owned by root with mode `0640`

#### Scenario: Target does not receive the decryption key
- **WHEN** an operator inspects a provisioned target filesystem after deployment
- **THEN** no `age` private key is present on the target
- **AND** no SOPS metadata file is required on the target for services to start

### Requirement: Image delivery uses controller-built archives without a registry

The canonical update flow SHALL build or reuse arm64 container images on the control machine, package them as OCI or Podman archives, copy them to each target only when the archive checksum or image digest changes, and load them into the target's local Podman image store. The flow SHALL NOT require GHCR, a LAN registry, or any other always-on registry service.

#### Scenario: Changed image archive is transferred and loaded
- **WHEN** the resolver image contents change and an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>`
- **THEN** the deployment flow builds or selects the new arm64 resolver image archive on the control machine
- **AND** copies the archive to the target
- **AND** runs `podman load` on the target before restarting `radiobox-resolver.service`

#### Scenario: Unchanged image archive is skipped
- **WHEN** an operator re-runs `ansible-playbook deploy/ansible/update.yml --limit <host>` with no image changes for a service
- **THEN** the deployment flow skips copying and loading that service's image archive
- **AND** does not restart the unchanged service

### Requirement: Bootstrap and update are idempotent and service-scoped

The canonical playbooks SHALL render env files, install Quadlet sources, load images, reload systemd, and restart only the services whose inputs changed. Unchanged services SHALL keep their running container identity. The verify playbook SHALL run required post-deploy checks and fail on required verification errors.

#### Scenario: Re-running update with no changes is a no-op
- **WHEN** an operator runs the update playbook twice against the same target with no inventory, secret, Quadlet, or image changes between runs
- **THEN** the second run reports no changes for service-specific tasks
- **AND** the running container identity for each unchanged service is preserved

#### Scenario: Changing one service input restarts only that service
- **WHEN** an operator changes only the resolver env or image inputs and runs the update playbook
- **THEN** `radiobox-resolver.service` is restarted
- **AND** unrelated services such as `radiobox-orchestrator.service` and `radiobox-piper.service` keep their existing running container identity

### Requirement: Lima bootstrap stops at VM creation and SSH reachability

The Lima helper SHALL create or refresh the VM, seed SSH access, and stop before runtime provisioning. It SHALL NOT remain the canonical place to install packages, write `/etc/radiobox/*.env`, load images, or restart Quadlets; those actions SHALL belong to the Ansible bootstrap or update playbooks.

#### Scenario: Fresh Lima VM is only made SSH-reachable by the helper
- **WHEN** an operator runs the Lima bootstrap helper against a missing or stale VM
- **THEN** the helper creates or refreshes the guest and verifies SSH reachability
- **AND** the guest still requires the Ansible bootstrap playbook to install runtime packages and services

#### Scenario: Service deployment does not require VM recreation
- **WHEN** a Lima VM is already SSH-reachable and the operator wants to update Radiobox services
- **THEN** the operator can run the Ansible update playbook directly
- **AND** does not need to re-run the Lima bootstrap helper first