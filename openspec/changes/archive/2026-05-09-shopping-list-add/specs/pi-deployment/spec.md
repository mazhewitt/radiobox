## MODIFIED Requirements

### Requirement: Pi runs the full Radiobox container stack

The system SHALL deploy the same seven containers (gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword, whatsapp) on the Pi 5 satellite as on the UTM VM, using the same Ansible roles, the same Quadlet templates, and the same arm64 image build pipeline. No Pi-specific container images, roles, or Quadlets SHALL exist.

#### Scenario: All seven containers active on the Pi

- **WHEN** `make deploy-pi` completes successfully
- **THEN** `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword radiobox-whatsapp` returns `active` for all seven on the Pi

#### Scenario: Pi reuses unchanged Ansible roles

- **WHEN** the bootstrap playbook runs against the `pi` host group
- **THEN** the role chain executed is identical to the UTM target (`base_packages`, `podman_systemd`, `gluetun_netns`, `image_delivery`, `env_rendering`, `quadlet_install`, `service_lifecycle`)
- **AND** no role contains a `when: inventory_hostname == 'radiobox-pi'` style branch

## ADDED Requirements

### Requirement: WhatsApp bridge container persists session state across restarts

The `radiobox-whatsapp` Quadlet SHALL mount a persistent named volume `radiobox-whatsapp-data` at the bridge's session-state path inside the container. Container restarts, image updates, and routine `systemctl restart` operations SHALL NOT cause the bridge to lose its WhatsApp Web pairing — only an explicit `podman volume rm radiobox-whatsapp-data` (or equivalent) SHALL force a fresh QR-pair ceremony.

#### Scenario: Session survives a container restart

- **GIVEN** the bridge is paired and authenticated to the dedicated Jarvis iPhone
- **WHEN** an operator runs `systemctl restart radiobox-whatsapp.service`
- **THEN** the bridge resumes its existing WhatsApp session within 30 seconds without prompting for a QR scan
- **AND** an immediate `add_to_shopping_list` call succeeds without manual intervention

#### Scenario: Session survives an image update

- **GIVEN** the bridge is paired and authenticated
- **WHEN** `make deploy-pi` rolls a new image SHA for `radiobox-whatsapp`
- **AND** the new container starts
- **THEN** the bridge resumes the existing session from the named volume
- **AND** no QR scan is required

#### Scenario: Volume removal forces re-pair

- **GIVEN** the bridge is paired and authenticated
- **WHEN** an operator runs `podman volume rm radiobox-whatsapp-data` and restarts the service
- **THEN** the bridge logs a fresh QR code and waits for pairing
- **AND** `add_to_shopping_list` calls fail with `whatsapp_unreachable` until the operator scans the QR with the Jarvis iPhone

### Requirement: WhatsApp group JID is per-host configurable

The system SHALL render the orchestrator's `RADIOBOX_SHOPPING_LIST_GROUP_JID` env var from a per-host Ansible variable, with no hostname-conditional branches in role tasks or templates. The Pi inventory SHALL set this to the production family group JID; the UTM inventory SHALL set it to a separate Jarvis-dev test group JID.

#### Scenario: Per-host JID values are rendered into the orchestrator env file

- **WHEN** `make deploy-pi` runs against a Pi host with `radiobox_shopping_list_group_jid` set in its host_vars
- **THEN** `/etc/radiobox/orchestrator.env` on the Pi contains `RADIOBOX_SHOPPING_LIST_GROUP_JID=<value>` matching the host_vars
- **AND** the same playbook run against UTM with a *different* host_var value renders UTM's env file with UTM's JID
- **AND** neither rendered file contains the other host's JID

#### Scenario: Missing JID host_var is detected at deploy time

- **WHEN** `make deploy-pi` runs against a host whose host_vars do NOT define `radiobox_shopping_list_group_jid`
- **THEN** the playbook fails with a clear error during the env-rendering phase
- **AND** no orchestrator env file is written
- **AND** no service restart is attempted

### Requirement: WhatsApp bridge runs without VPN attachment

The `radiobox-whatsapp` Quadlet SHALL connect to the host network directly (or to the standard inter-container network), NOT through the gluetun VPN container. WhatsApp Web is geo-neutral and routing it through the UK VPN is unnecessary; routing it through gluetun would couple bridge availability to VPN session health, which would compound failure modes.

#### Scenario: Bridge does not depend on gluetun

- **WHEN** the gluetun service is stopped on the Pi
- **THEN** `systemctl is-active radiobox-whatsapp.service` reports `active`
- **AND** an `add_to_shopping_list` call succeeds (assuming the bridge is paired and the public internet is reachable)
- **AND** the bridge's Quadlet does NOT include a `Network=container:gluetun` directive
