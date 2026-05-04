## MODIFIED Requirements

### Requirement: Chromium runtime unit is sourced from a Quadlet `.container` file

The systemd unit that runs the Chromium-in-`bbc` container SHALL have its source-of-truth as `/etc/containers/systemd/radiobox-bbc-chromium.container`. The Quadlet source SHALL generate the existing `radiobox-bbc-chromium.service` unit, and the canonical deployment automation flow SHALL install or update that Quadlet source on the target. The Quadlet source SHALL declare `Network=container:radiobox-gluetun` so the container joins Gluetun's `bbc` network namespace.

#### Scenario: Quadlet source is present and references Gluetun by container name
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` successfully
- **THEN** `/etc/containers/systemd/radiobox-bbc-chromium.container` exists on the target
- **AND** the file contains `Network=container:radiobox-gluetun`
- **AND** `systemctl cat radiobox-bbc-chromium.service` reports the unit was generated from that Quadlet source

#### Scenario: Generated unit preserves the slice-3 lifecycle semantics
- **WHEN** the generated `radiobox-bbc-chromium.service` is inspected after deployment
- **THEN** it preserves the equivalent of `BindsTo=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, and `Restart=on-failure`
- **AND** it preserves the force-remove-before-start behaviour for any prior container with the same name

#### Scenario: Legacy hand-written Chromium unit is removed by deployment automation
- **WHEN** the update playbook runs on a guest that still has `/etc/systemd/system/radiobox-bbc-chromium.service`
- **THEN** the legacy file no longer exists after the run
- **AND** the Quadlet `.container` file is the only authoritative unit source for Chromium

### Requirement: Browser runtime is a pinned container image, not a host binary
The Chromium runtime SHALL be supplied by a Podman container image built from this repository. The image SHALL be tagged deterministically and the Chromium service SHALL reference that exact tag in the local Podman image store. The canonical deployment flow SHALL deliver the image to the target as a controller-built archive and SHALL NOT require an external registry.

#### Scenario: Image is built and loaded on the guest through deployment automation
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` and the Chromium image changed
- **THEN** the deployment flow builds or selects a deterministic Chromium image archive on the control machine
- **AND** loads that archive into the target's local Podman image store
- **AND** the Chromium Quadlet references that exact deterministic tag rather than `:latest`

#### Scenario: Container fails to start on missing local image
- **WHEN** the Chromium service starts and the referenced local image tag is not present in the target's Podman image store
- **THEN** the unit logs a clear error naming the missing image tag
- **AND** exits non-zero before binding the CDP port