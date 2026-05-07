# pi-deployment Specification

## Purpose

Defines the Raspberry Pi 5 satellite as a supported deployment target for the full Radiobox container stack. The Pi mirrors the UTM VM operationally — same six containers, same Ansible role chain, same arm64 image build pipeline, same Quadlet templates — with only host-specific configuration differing (USB audio passthrough, Mac-Studio-hosted Ollama as the sole off-Pi runtime dependency).

## Requirements

### Requirement: Pi runs the full Radiobox container stack
The system SHALL deploy the same six containers (gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword) on the Pi 5 satellite as on the UTM VM, using the same Ansible roles, the same Quadlet templates, and the same arm64 image build pipeline. No Pi-specific container images, roles, or Quadlets SHALL exist.

#### Scenario: All six containers active on the Pi
- **WHEN** `make deploy-pi` completes successfully
- **THEN** `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword` returns `active` for all six on the Pi

#### Scenario: Pi reuses unchanged Ansible roles
- **WHEN** the bootstrap playbook runs against the `pi` host group
- **THEN** the role chain executed is identical to the UTM target (`base_packages`, `podman_systemd`, `gluetun_netns`, `image_delivery`, `env_rendering`, `quadlet_install`, `service_lifecycle`)
- **AND** no role contains a `when: inventory_hostname == 'radiobox-pi'` style branch

### Requirement: USB audio device is passed through to the wakeword and piper containers
The system SHALL detect `/dev/snd` on the Pi at deploy time and configure the wakeword and piper Quadlets to expose it via `AddDevice=/dev/snd` and `GroupAdd=audio`. This SHALL use the existing `image_delivery` role's auto-detection mechanism without additional Pi-specific logic.

#### Scenario: USB mic visible inside wakeword container
- **WHEN** a USB microphone is plugged into the Pi and the deploy has run
- **THEN** `podman exec radiobox-wakeword arecord -l` lists the USB capture device
- **AND** `podman inspect radiobox-wakeword` shows the `audio` GID in the container's supplementary groups

#### Scenario: No audio device passthrough on hosts without /dev/snd
- **WHEN** the same playbook runs on a host with no sound hardware (e.g., a CI fixture VM)
- **THEN** the rendered Quadlet contains the `# AddDevice omitted` comment, not an `AddDevice=` line
- **AND** the wakeword container starts but logs a clear warning about absent capture hardware

### Requirement: Pi orchestrator reaches Ollama on the Mac Studio
The Pi orchestrator SHALL call out to the Ollama instance on the Mac Studio (the only remote runtime dependency). No other Radiobox service SHALL run off-Pi.

#### Scenario: Orchestrator config points at Mac Studio Ollama
- **WHEN** the deploy has rendered `/etc/radiobox/orchestrator.env` on the Pi
- **THEN** `OLLAMA_BASE_URL` resolves to the Mac Studio LAN IP (`192.168.1.117:11434` or the operator's overriding host_var)
- **AND** `curl -s $OLLAMA_BASE_URL/api/tags` from the Pi returns a 200 response listing installed models

#### Scenario: Pi has no dependency on the UTM VM at runtime
- **WHEN** the UTM VM is shut down
- **THEN** all Pi containers continue running and `bash deploy/satellite/health-check.sh` against the Pi reports `healthy`

### Requirement: Operator workflow on the Pi parallels the UTM workflow
The system SHALL provide `make deploy-pi`, `make update-pi`, `make verify-pi`, and `make test-pi-connection` Makefile targets that operate on the Pi exactly the way `make deploy-utm` operates on the UTM. Each Pi target SHALL be a one-line wrapper around `ansible-playbook ... --limit pi`.

#### Scenario: deploy-pi is idempotent
- **WHEN** `make deploy-pi` is run twice in succession with no source changes
- **THEN** the second run's PLAY RECAP shows `changed=0`
- **AND** the running container identities (creation timestamps) are unchanged

#### Scenario: test-pi-connection succeeds without sudo
- **WHEN** `make test-pi-connection` is run and the Pi is reachable
- **THEN** the check exits 0 within 10 seconds without prompting for a password
