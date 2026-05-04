## ADDED Requirements

### Requirement: Wakeword runs as a Quadlet-managed root-netns container under deployment automation

The canonical deployment flow SHALL install a Quadlet source at `/etc/containers/systemd/radiobox-wakeword.container`, render `/etc/radiobox/wakeword.env` from inventory vars and secrets, and manage `radiobox-wakeword.service` in the root network namespace. The deployment contract SHALL support both `fixture` and `alsa` modes through env-file changes alone and SHALL NOT require Quadlet edits to switch between them on a capable host.

#### Scenario: Deployment renders env and installs the wakeword unit
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` for a target where wakeword is enabled
- **THEN** `/etc/containers/systemd/radiobox-wakeword.container` exists with the canonical repository content
- **AND** `/etc/radiobox/wakeword.env` exists with the rendered target-specific configuration
- **AND** `systemctl cat radiobox-wakeword.service` reports Quadlet generator output
- **AND** `systemctl is-active radiobox-wakeword.service` reports `active`

#### Scenario: Switching from fixture to ALSA is an env-only change on capable hosts
- **WHEN** the target exposes `/dev/snd` and the operator changes only the wakeword inventory vars from `fixture` mode to `alsa` mode
- **AND** the operator runs the update playbook
- **THEN** the deployment flow updates `/etc/radiobox/wakeword.env`
- **AND** restarts `radiobox-wakeword.service`
- **AND** does not require any edit to the wakeword Quadlet source

### Requirement: Wakeword deployment participates in the canonical verify flow

The canonical verify flow SHALL include wakeword deployment checks when wakeword is enabled for the target. Required checks SHALL cover Quadlet source presence, generated unit activity, and wakeword health or verifier integration appropriate to the target mode.

#### Scenario: Verify flow checks wakeword on enabled targets
- **WHEN** an operator runs `ansible-playbook deploy/ansible/verify.yml --limit <host>` for a target where wakeword is enabled
- **THEN** the flow asserts that `radiobox-wakeword.container` exists
- **AND** the flow asserts that `radiobox-wakeword.service` is active
- **AND** the flow reports a failure if the enabled wakeword service is missing or unhealthy

#### Scenario: Verify flow skips wakeword on disabled targets
- **WHEN** an operator runs the verify playbook for a target where wakeword is disabled by inventory configuration
- **THEN** the wakeword-specific checks are skipped with a clear reason
- **AND** the overall verification result is determined by the remaining enabled services