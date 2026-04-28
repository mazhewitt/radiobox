# resolver-packaging

## Purpose
Describe the container packaging and deployment lifecycle for the Fastify resolver running on the VM, including image build, Quadlet management, runtime configuration, and upgrade behavior.
## Requirements
### Requirement: Capability retained only for archive lineage

The `vm-service-packaging` capability SHALL remain as a historical stub after resolver-consolidation is archived. New packaging requirements for the service formerly known as vm-service MUST be added under `resolver-packaging`, not here.

#### Scenario: Reader follows the superseded capability to its replacement

- **WHEN** a contributor reads `openspec/specs/vm-service-packaging/spec.md`
- **THEN** they are told that the capability is superseded by `resolver-packaging`
- **AND** they are directed to add or modify packaging requirements in `resolver-packaging` instead of reviving `vm-service-packaging`

