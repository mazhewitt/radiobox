## ADDED Requirements

### Requirement: Default offline test entry point

The repository SHALL provide a single top-level command that runs the full offline test matrix (Rust workspace, resolver offline tests, future satellite unit tests) without requiring a VM, VPN, BBC session, running resolver, or other live infrastructure.

#### Scenario: Clean-clone offline run is green

- **WHEN** a contributor clones the repository on a supported developer machine
- **AND** installs the documented local toolchains (Rust, Node, npm)
- **AND** runs `make test-all`
- **THEN** the command runs the Rust workspace tests
- **AND** runs the resolver offline test suite via `npm test` inside `resolver/`
- **AND** completes successfully with no live infrastructure available
- **AND** does not invoke any test that requires `RADIOBOX_LIVE_INTEGRATION`, a deployed VM, the UK VPN, a BBC session, or live Ollama

#### Scenario: Resolver default test command is offline only

- **WHEN** a contributor runs `npm test` inside `resolver/`
- **THEN** the command runs only offline unit and contract tests
- **AND** the live integration tests in `tests/integration/resolver.integration.test.ts` and `tests/integration/bbc-sounds.integration.test.ts` are skipped because `RADIOBOX_LIVE_INTEGRATION` is not set
- **AND** the command exits successfully with no running resolver or VPN

### Requirement: Live integration tests are opt-in only

The resolver live integration tests SHALL be skipped by default and SHALL execute only when `RADIOBOX_LIVE_INTEGRATION=1` is set, with the documented VM, VPN, BBC session, and Chromium preconditions in place.

#### Scenario: Live BBC integration is gated by environment variable

- **WHEN** a contributor runs `npm test` inside `resolver/` without setting `RADIOBOX_LIVE_INTEGRATION`
- **THEN** `tests/integration/bbc-sounds.integration.test.ts` is skipped using the same gate pattern as `tests/integration/resolver.integration.test.ts`
- **AND** the test run does not attempt to contact a running resolver or BBC

#### Scenario: Live BBC integration runs when explicitly opted in

- **WHEN** a contributor runs `RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=<url> npm run test:integration:live` inside `resolver/`
- **AND** the documented preconditions (running resolver, UK VPN, BBC session, Chromium) are in place
- **THEN** `tests/integration/bbc-sounds.integration.test.ts` and `tests/integration/resolver.integration.test.ts` execute against the live resolver
- **AND** failures surface BBC, VPN, or browser regressions in the dedicated live lane

### Requirement: Live VM test entry point

The repository SHALL provide a single top-level command that documents and runs the live VM test invocations, including resolver live integration, orchestrator live integration, and deploy-side fixture E2E scripts.

#### Scenario: Live VM target documents and runs Lane B commands

- **WHEN** an operator runs `make test-live-vm` with the live preconditions in place
- **THEN** the target invokes the live resolver integration, orchestrator live integration, and deploy-side fixture E2E scripts in a documented order
- **AND** the target's preconditions (running VM, UK VPN, BBC session, Chromium, Ollama) are documented in `deploy/TESTING.md`
- **AND** the target is never invoked by `make test-all`

### Requirement: CI Lane A gates every PR on the offline matrix

The CI configuration SHALL run `make test-all` on every pull request and push to the default branch, and PR merging SHALL be gated on its success.

#### Scenario: Lane A runs the full offline matrix on PRs

- **WHEN** a pull request is opened or updated
- **THEN** the CI workflow runs `make test-all`
- **AND** the workflow fails when any test in the offline matrix fails
- **AND** the PR cannot be merged if Lane A fails

#### Scenario: Lane A does not invoke live tests

- **WHEN** the CI workflow runs `make test-all`
- **THEN** no test gated by `RADIOBOX_LIVE_INTEGRATION`, `--ignored`, or a deployed-VM precondition is invoked
- **AND** the workflow does not require runner secrets for VPN, BBC session, or live Ollama

### Requirement: Lane B is documented and operator-invoked

The repository SHALL document Lane B invocation in `deploy/TESTING.md`, including the live preconditions and the sequence of commands an operator runs to validate the deployed system.

#### Scenario: Operator follows documented Lane B steps

- **WHEN** an operator wants to validate live BBC, VPN, browser, or wake-word behavior
- **THEN** `deploy/TESTING.md` describes the required preconditions (running VM, UK VPN, BBC session, Chromium, Ollama)
- **AND** lists the exact commands for resolver live integration, orchestrator live integration, and the deploy-side fixture E2E scripts
- **AND** is cross-linked from `TEST_STRATEGY.md` and the `README.md` Testing section

### Requirement: Lane C and satellite pytest are deferred but reserved

The test harness SHALL leave room for a Lane C (Pi hardware-parity) suite and a satellite Python pytest harness without committing infrastructure for either until the supporting hardware or tests exist.

#### Scenario: No empty harness ships in the default lane

- **WHEN** `make test-all` runs on a clean clone
- **THEN** it does not invoke a Python pytest harness for satellite, because no satellite Python tests are committed yet
- **AND** the Makefile is structured so that adding `pytest` invocation in a future change is a localized edit, not a structural change

#### Scenario: Lane C is documented as a future capability

- **WHEN** a contributor reads `TEST_STRATEGY.md` or `deploy/TESTING.md`
- **THEN** Lane C (Pi hardware-parity) is described as a future capability that depends on deployed Pi hardware
- **AND** no Lane C workflow, target, or stub is committed in this change
