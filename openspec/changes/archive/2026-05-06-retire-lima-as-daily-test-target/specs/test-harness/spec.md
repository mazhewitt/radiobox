## MODIFIED Requirements

### Requirement: Single laptop test command

The repository SHALL provide a single top-level laptop command that runs the layered Radiobox test suite in dependency order across local processes and UTM.

#### Scenario: Full laptop run executes layers in order

- **WHEN** a developer runs `make test-all` on a supported laptop
- **AND** the documented local toolchains, UTM target, BBC/VPN credentials, BBC session state, and Ollama endpoint are available
- **THEN** the command first runs local isolated unit tests
- **AND** then runs local mocked component tests
- **AND** then runs UTM-backed full wake-word/audio end-to-end tests
- **AND** does not create, start, stop, or otherwise contact a Lima instance during `make test-all`
- **AND** exits non-zero on the first failed layer

#### Scenario: Local layers do not require VM infrastructure

- **WHEN** `make test-all` starts
- **THEN** the local unit and mocked component stages run before UTM is contacted
- **AND** those stages do not require a VM, VPN, BBC session, running resolver, live Chromium, live audio, or live BBC endpoint

### Requirement: UTM-backed full e2e is developer-managed

The laptop test harness SHALL run full audio and wake-word end-to-end checks against an already-running developer-managed UTM target, and SHALL NOT manage the UTM VM lifecycle.

#### Scenario: UTM full e2e uses existing target

- **WHEN** `make test-all` reaches the UTM-backed full e2e stage
- **AND** the documented UTM provider variables identify an already-running target
- **THEN** the harness connects to that target through the existing remote/deploy abstraction
- **AND** runs the full wake-word/audio end-to-end scripts against UTM
- **AND** runs the resolver Tier 1 RSS live integration against the UTM resolver as part of the same stage
- **AND** reports failures from those scripts as failures of `make test-all`

#### Scenario: UTM is not mutated by harness lifecycle

- **WHEN** `make test-all` runs, fails, is interrupted, or completes successfully
- **THEN** the harness does not start, stop, delete, recreate, snapshot, restore, or reconfigure the UTM VM
- **AND** the UTM VM remains under developer control

#### Scenario: Missing UTM preconditions fail clearly

- **WHEN** `make test-all` reaches the UTM-backed stage
- **AND** the required UTM target configuration is missing or unreachable
- **THEN** the command fails with an actionable precondition message
- **AND** does not silently report the full suite as successful

#### Scenario: Partial run can skip UTM explicitly

- **WHEN** a developer runs `make test-all SKIP_UTM_E2E=1`
- **THEN** the command runs the local stage only
- **AND** skips UTM-backed full e2e with an explicit message
- **AND** reports that the run was partial and did not validate full audio/wake-word e2e

### Requirement: Test documentation describes target ownership

The repository SHALL document how to run the single laptop test command, the from-scratch deployment target, the local prerequisites, UTM ownership rules, and partial-run flags.

#### Scenario: Developer reads laptop test runbook

- **WHEN** a developer opens `deploy/TESTING.md`
- **THEN** it documents `make test-all` as `local + UTM`
- **AND** documents `make test-from-scratch-deployment` as the explicit fresh-bootstrap validator
- **AND** lists local, UTM, VPN/BBC, BBC session, Ollama, Chromium, and audio preconditions
- **AND** states that UTM must already be running and is never lifecycle-managed by the harness
- **AND** states that the from-scratch deployment target creates and tears down a disposable Lima instance
- **AND** identifies which file changes (under `deploy/ansible/**`, `deploy/vm/bootstrap_lima_vm.py`, or Quadlet unit files) should trigger a from-scratch run before merge
- **AND** documents the explicit flag for skipping UTM full e2e
- **AND** describes podcast live integration tests and their network requirements
- **AND** links back to `TEST_STRATEGY.md`

## REMOVED Requirements

### Requirement: Lima-backed stages are disposable and harness-owned

**Reason**: Lima is removed from the default `make test-all` flow. The disposable, harness-owned Lima lifecycle is preserved only inside the new explicit `make test-from-scratch-deployment` target, which has its own requirement below. The original Lima-stage requirement no longer matches the harness shape.

**Migration**: For fresh-bootstrap validation, run `make test-from-scratch-deployment`. For day-to-day VM-backed integration, use the UTM stage (`make test-all` or `make test-utm`). The retired iteration targets (`make test-iter`, `make test-lima`) and knobs (`LIMA_KEEP_INSTANCE`, `LIMA_REBUILD_IMAGES`, `LIMA_VM_MEMORY_GIB`, `LIMA_AUDIO_DEVICE`) have no replacement; the inner loop is `make test-local`.

## ADDED Requirements

### Requirement: From-scratch deployment validation target

The repository SHALL provide a separate top-level command that validates the bootstrap and Quadlet-stack provisioning path against a disposable, fresh Lima instance, and SHALL NOT include this command in the default `make test-all` flow.

#### Scenario: From-scratch target provisions and verifies a clean Lima instance

- **WHEN** a developer runs `make test-from-scratch-deployment` on a supported laptop
- **AND** the documented Lima prerequisites, BBC/VPN credentials, and Ollama endpoint are available
- **THEN** the harness creates a disposable Lima test instance from a clean Debian image
- **AND** applies `deploy/ansible/bootstrap.yml` to that instance
- **AND** runs the existing verification role to assert that Quadlet-managed services are healthy on the freshly bootstrapped instance
- **AND** tears down the Lima instance after the run completes, fails, or is interrupted
- **AND** exits non-zero if any verification step fails

#### Scenario: From-scratch target uses null audio only

- **WHEN** `make test-from-scratch-deployment` provisions a Lima instance
- **THEN** the instance is configured with no host audio passthrough
- **AND** Radiobox audio outputs are configured for null mode
- **AND** the run does not attempt real microphone or speaker validation

#### Scenario: From-scratch target is excluded from `make test-all`

- **WHEN** `make test-all` runs
- **THEN** it does not invoke `make test-from-scratch-deployment` directly or indirectly
- **AND** it does not create, start, or contact a Lima instance

#### Scenario: From-scratch cleanup runs on failure

- **WHEN** any step inside `make test-from-scratch-deployment` fails
- **THEN** the command exits non-zero
- **AND** still attempts to stop and delete the dedicated Lima test instance before exiting
- **AND** does not delete or stop any Lima instance other than the dedicated test instance

### Requirement: UTM target has a first-class inventory entry

The Ansible inventory SHALL identify the UTM target through a dedicated inventory entry, independent of any Lima-specific naming or environment-variable indirection.

#### Scenario: UTM deploys without Lima env-override indirection

- **WHEN** a developer runs the UTM deployment script
- **THEN** the script targets a UTM-named inventory entry directly
- **AND** does not require setting `RADIOBOX_LIMA_SSH_HOST`, `RADIOBOX_LIMA_SSH_PORT`, or `RADIOBOX_LIMA_SSH_USER` to point a Lima inventory at the UTM host
- **AND** shared host_vars are stored under a technology-neutral name (e.g. `radiobox-vm`) rather than `radiobox-lima`
