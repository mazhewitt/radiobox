## Why

`TEST_STRATEGY.md` now defines a layered test model that progresses from isolated units, to mocked components, to single-layer live integrations, to composed integrations, to wake-word end-to-end tests. The current harness does not give a developer one laptop command that can run that full progression.

The current gaps are:

- `npm test` in `resolver/` runs `bbc-sounds.integration.test.ts` unconditionally, requiring a running resolver, UK VPN, BBC session, and Chromium, so it fails on a normal laptop setup.
- Local, Lima-backed, and UTM-backed tests are invoked through separate scripts and tribal knowledge.
- The faster VM-backed checks should run against Lima where possible because Lima is cheaper to recreate and faster to iterate on.
- Full audio and wake-word end-to-end coverage needs UTM because it is the closest laptop target for real audio passthrough before Pi hardware.
- The harness must be careful about VM ownership: disposable Lima instances may be created and torn down by the test command, but UTM is controlled by the developer and must not be stopped, deleted, or reconfigured automatically.

## What Changes

- Add a single top-level laptop test command, `make test-all`, that runs the layered suite in dependency order.
- Keep resolver live tests opt-in by gating `resolver/tests/integration/bbc-sounds.integration.test.ts` behind `RADIOBOX_LIVE_INTEGRATION=1`, matching `resolver.integration.test.ts`.
- Split `resolver/package.json` scripts so `npm test` remains offline/mocked and `npm run test:integration:live` runs only when explicitly requested by the top-level harness.
- Teach `make test-all` to run:
  - local isolated unit and mocked component tests on the laptop
  - single-layer and composed live tests against a disposable Lima VM where real audio is not required
  - full wake-word/audio end-to-end tests against a developer-managed UTM VM
- Ensure the Lima portion is torn down at the end of `make test-all`, including on failure.
- Ensure the UTM portion never starts, stops, deletes, snapshots, or reconfigures the UTM VM; it only connects to an already-running, developer-provided target.
- Document the laptop command, Lima lifecycle, UTM preconditions, and skip/fail behaviour in `deploy/TESTING.md` and link it from `TEST_STRATEGY.md`.
- Defer CI integration, scheduled live lanes, and Pi hardware-parity automation to follow-up changes.

## Capabilities

### New Capabilities

- `test-harness`: defines the single laptop test command, resolver live-test gating, Lima-backed test lifecycle, UTM-backed full e2e invocation, and documentation for running the layered suite.

### Modified Capabilities

- None. This change introduces harness/process structure; no runtime behaviour or API surface is affected.

## Impact

- Adds or updates a top-level `Makefile`.
- Modifies `resolver/package.json` test scripts.
- Adds a `RADIOBOX_LIVE_INTEGRATION=1` gate at the top of `resolver/tests/integration/bbc-sounds.integration.test.ts`.
- Adds harness logic for creating/using/tearing down the Lima test VM.
- Adds harness logic for connecting to a developer-managed UTM target without controlling its lifecycle.
- Adds or updates `deploy/TESTING.md` with the laptop runbook.
- No CI workflow changes in this change.
- No runtime code, container image, or service API changes.
- No destructive UTM lifecycle operations.

## Out of Scope

- CI Lane A/Lane B/Lane C wiring.
- Scheduled or workflow-dispatch live tests.
- Pi hardware-parity automation.
- Adding new test scenarios beyond wiring existing tests into the layered laptop command.
- Creating a satellite Python pytest suite before satellite has committed Python tests.
- Solving UTM provisioning, UTM startup, or UTM audio configuration inside the test harness.
- Destroying or mutating developer-managed UTM VMs.
