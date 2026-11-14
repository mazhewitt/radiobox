## ADDED Requirements

### Requirement: Gemini API key is provisioned from SOPS via Ansible

The Gemini API key SHALL be stored as a SOPS-encrypted value in the inventory and rendered by Ansible into the orchestrator environment as `RADIOBOX_GEMINI_API_KEY`. When the encrypted value is absent, the deploy SHALL NOT fail and SHALL render no key line, so the `web_query` skill reports its honest failure reply. `RADIOBOX_GEMINI_MODEL` SHALL be plain (unencrypted) configuration.

#### Scenario: Deploy with a configured key provisions it

- **WHEN** the operator deploys and the SOPS inventory contains the Gemini key
- **THEN** the orchestrator environment contains `RADIOBOX_GEMINI_API_KEY`

#### Scenario: Deploy without a key does not fail

- **WHEN** the operator deploys and no Gemini key is set
- **THEN** the deploy completes and the orchestrator environment has no `RADIOBOX_GEMINI_API_KEY` line
