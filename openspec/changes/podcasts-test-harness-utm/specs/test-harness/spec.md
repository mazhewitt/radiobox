## MODIFIED Requirements

### Requirement: Resolver live tests are gated

Resolver live integration tests SHALL be skipped by default and SHALL execute only when the top-level harness explicitly opts into live execution.

#### Scenario: Resolver default test command is offline

- **WHEN** a developer runs `npm test` inside `resolver/`
- **THEN** the command runs offline unit and mocked component tests
- **AND** `tests/integration/resolver.integration.test.ts` is skipped unless `RADIOBOX_LIVE_INTEGRATION=1` is set
- **AND** `tests/integration/bbc-sounds.integration.test.ts` is skipped using the same gate pattern
- **AND** `tests/integration/podcast.integration.test.ts` is skipped using the same gate pattern
- **AND** the command exits successfully with no running resolver, VM, VPN, BBC session, or Chromium

#### Scenario: Top-level harness opts into live resolver tests

- **WHEN** `make test-all` reaches a Lima or UTM live resolver stage
- **THEN** the harness sets `RADIOBOX_LIVE_INTEGRATION=1`
- **AND** sets `RESOLVER_URL` to the target resolver endpoint
- **AND** invokes the live resolver integration script explicitly

### Requirement: UTM-backed full e2e is developer-managed

The laptop test harness SHALL run full audio and wake-word end-to-end checks against an already-running developer-managed UTM target, and SHALL NOT manage the UTM VM lifecycle.

#### Scenario: UTM full e2e uses existing target

- **WHEN** `make test-all` reaches the UTM-backed full e2e stage
- **AND** the documented UTM provider variables identify an already-running target
- **THEN** the harness connects to that target through the existing remote/deploy abstraction
- **AND** runs the full wake-word/audio end-to-end scripts against UTM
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
- **THEN** the command runs local and Lima-backed stages
- **AND** skips UTM-backed full e2e with an explicit message
- **AND** reports that the run was partial and did not validate full audio/wake-word e2e

### Requirement: Test documentation describes target ownership

The repository SHALL document how to run the single laptop test command, including local prerequisites, Lima lifecycle, UTM ownership rules, and partial-run flags. The documentation SHALL describe podcast-specific live test expectations.

#### Scenario: Developer reads laptop test runbook

- **WHEN** a developer opens `deploy/TESTING.md`
- **THEN** it documents `make test-all`
- **AND** lists the local, Lima, UTM, VPN/BBC, BBC session, Ollama, Chromium, and audio preconditions
- **AND** states that Lima is disposable and torn down by the harness
- **AND** states that UTM must already be running and is never lifecycle-managed by the harness
- **AND** documents the explicit flag for skipping UTM full e2e
- **AND** describes podcast live integration tests and their network requirements
- **AND** links back to `TEST_STRATEGY.md`

## ADDED Requirements

### Requirement: Podcast fixture e2e runs in UTM stage
The UTM e2e stage SHALL execute a podcast-specific fixture script that verifies full-stack podcast playback through the orchestrator voice pipeline.

#### Scenario: UTM stage runs podcast fixture e2e
- **WHEN** `make test-all` reaches the UTM e2e stage
- **AND** the UTM target is reachable
- **THEN** the harness executes `deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh`
- **AND** reports the fixture result as part of the UTM stage pass/fail status

#### Scenario: Podcast fixture skipped when WAV files missing
- **WHEN** `make test-all` reaches the UTM e2e stage
- **AND** the required podcast WAV fixture files are absent
- **THEN** the podcast fixture script exits with code 0
- **AND** the overall UTM stage continues to next fixture