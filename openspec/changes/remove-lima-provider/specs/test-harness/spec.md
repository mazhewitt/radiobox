## ADDED Requirements

### Requirement: From-scratch target is deploy-vm plus test-all

The repository SHALL provide a separate top-level command, `make test-from-scratch-deployment`, that runs `make deploy-vm` and then `make test-all` against the existing developer-managed dev VM, and SHALL NOT be invoked by `make test-all`.

#### Scenario: From-scratch target deploys then runs the full suite

- **WHEN** a developer runs `make test-from-scratch-deployment`
- **THEN** it runs `make deploy-vm` against the dev VM
- **AND** then runs `make test-all`
- **AND** exits non-zero if either step fails, without running `make test-all` after a failed deploy

#### Scenario: From-scratch target is not invoked by `make test-all`

- **WHEN** `make test-all` runs
- **THEN** it does not invoke `make test-from-scratch-deployment` directly or indirectly

## MODIFIED Requirements

### Requirement: Test documentation describes target ownership

The repository SHALL document how to run the single laptop test command, the from-scratch deployment target, the local prerequisites, UTM ownership rules, and partial-run flags.

#### Scenario: Developer reads laptop test runbook

- **WHEN** a developer opens `deploy/TESTING.md`
- **THEN** it documents `make test-all` as `local + UTM`
- **AND** documents `make test-from-scratch-deployment` as `make deploy-vm` followed by `make test-all`
- **AND** lists local, UTM, VPN/BBC, BBC session, Ollama, Chromium, and audio preconditions
- **AND** states that UTM must already be running and is never lifecycle-managed by the harness
- **AND** states that the from-scratch deployment target is only needed for structural bootstrap changes to `update.yml`
- **AND** documents the explicit flag for skipping UTM full e2e
- **AND** describes podcast live integration tests and their network requirements
- **AND** links back to `TEST_STRATEGY.md`

## REMOVED Requirements

### Requirement: From-scratch deployment validation target

**Reason**: It validated bootstrap against a disposable Lima instance; the Lima provider is deleted (⚑9).
**Migration**: `make test-from-scratch-deployment` now runs `make deploy-vm` then `make test-all` (see "From-scratch target is deploy-vm plus test-all").
