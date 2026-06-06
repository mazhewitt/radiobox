## ADDED Requirements

### Requirement: Hue app_key is provisioned from SOPS via Ansible

The Hue Bridge app_key SHALL be stored as a SOPS-encrypted value in the Pi inventory and rendered by Ansible to the orchestrator's app_key mount path on deploy, so that a Pi reinstall or first deploy brings Hue control up with no manual `scp`/`install` step. When the encrypted value is present, the deploy SHALL write the `{app_key, bridge_ip}` JSON file with file permissions readable by the orchestrator process (mode `0640`, root-owned). When the encrypted value is absent, the deploy SHALL NOT fail and SHALL leave any existing on-host app_key file untouched.

#### Scenario: Fresh Pi deploy provisions the app_key
- **WHEN** the operator runs the Pi deploy on a freshly imaged Pi and the SOPS inventory contains the Hue app_key value
- **THEN** Ansible renders the app_key JSON to the configured mount path with mode `0640` and the orchestrator starts with Hue control available, no manual file copy required

#### Scenario: Deploy without a configured app_key does not fail
- **WHEN** the operator runs the Pi deploy and no Hue app_key value is set in the inventory
- **THEN** the deploy completes successfully and does not overwrite or remove any existing on-host app_key file

### Requirement: Hue re-pair and rotation has tooling and a runbook

Re-pairing the Hue Bridge (after a factory reset, key revocation, or bridge replacement) SHALL be supported by an operator workflow (`make rotate-hue`) that runs the existing pairing flow and updates the SOPS-encrypted inventory entry, and by a documented runbook describing the recovery recipe. The workflow SHALL require operator confirmation before overwriting the stored key.

#### Scenario: Operator rotates the Hue key after a bridge reset
- **WHEN** the operator runs `make rotate-hue` and completes the link-button pairing
- **THEN** the tool mints a new app_key, updates the SOPS-encrypted inventory entry after confirmation, and the next deploy provisions the new key to the Pi

#### Scenario: Recovery recipe is documented
- **WHEN** an operator needs to recover Hue control and consults the runbook
- **THEN** the runbook describes the re-pair, SOPS-update, and redeploy steps without relying on conversation history
