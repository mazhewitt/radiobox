# Radiobox automated test strategy

This document defines how Radiobox should validate changes from fast offline unit tests through live end-to-end runs, using the architecture described in [DESIGN.md](./DESIGN.md).

## Architecture under test

Radiobox has three main runtime areas:

- **Rust workspace** — shared mappings, voice/tool resolution, orchestrator HTTP + CLI + MCP surface
- **Resolver (`resolver/`)** — Node/TypeScript service that owns Tier 1 RSS, Tier 2 BBC APIs, Tier 3 Playwright/Chromium resolution, and playback
- **Satellite / deploy path** — Python wake-word service plus shell-based provisioning and deployed fixture checks

The current runtime is VM-centred; the target runtime in `DESIGN.md` is Pi-centred with:

- **root netns** for orchestrator, wake-word, TTS, MCP, LAN access
- **bbc netns** for resolver, Chromium, mpv, and UK-routed access

The test strategy must validate both the **logical contract boundaries** and the **split-network deployment shape**.

## Current state

### What exists today

- **Rust tests are the strongest part of the suite.**
  - `cargo test` passes on a clean clone.
  - Coverage includes unit tests, MCP contract tests, resolver contract tests, CLI tests, offline level-4 golden-WAV tests, and HTTP end-to-end tests.
  - Live voice/Ollama tests exist but are explicitly ignored unless requested.
- **Resolver has good unit coverage and some live integration coverage.**
  - `npm run build` passes after `npm install`.
  - Unit tests cover routing, playback, browser lifecycle, RSS, MediaSelector, and mocked resolver flows.
  - `tests/integration/resolver.integration.test.ts` is already correctly gated behind `RADIOBOX_LIVE_INTEGRATION=1`.
- **Resolver also has an always-live suite.**
  - `tests/integration/bbc-sounds.integration.test.ts` assumes a running resolver at `RESOLVER_URL` (default `http://localhost:3000`), plus VM, VPN, Chromium, and BBC login/session state.
  - Because it is not gated, `npm test` currently fails on a normal developer machine with no running service.
- **Satellite coverage is thin.**
  - There are deploy-side shell checks such as `deploy/satellite/tests/wakeword-fixture-e2e.sh`.
  - There are no committed Python unit tests for `satellite/src/wakeword.py`.
- **CI coverage is narrow.**
  - `.github/workflows/ci.yml` currently runs only `cargo test -p radiobox-orchestrator --test level4_e2e`.

### Current-state problems

- There is **no single command** that a contributor can run to get a reliable answer from unit through end-to-end.
- The default resolver test entry point mixes **offline** and **live** concerns.
- The suite does not yet reflect the full architecture in `DESIGN.md`: root netns, `bbc` netns, resolver playback ownership, wake-word dispatch, and deploy shape are tested in separate, inconsistent ways.
- Feature work is not driven by a shared scenario model, so extending Tier 2/Tier 3 behaviours risks adding one-off tests instead of reusable coverage.

## Target state

The target state is a **layered, scenario-driven test system** with:

- one fast default path for every pull request
- one live VM path for UK/VPN/browser validation
- one hardware-parity path for the eventual Pi deployment shape
- one reusable way to add new feature coverage without inventing a new test style each time

In the target state:

- `test-all` runs every **offline** check needed for PR confidence on a clean clone.
- `test-live-vm` runs every **live** check that requires the VM, UK VPN, BBC session, Chromium, and playback stack.
- live tests are **opt-in** locally and in CI, never part of the default offline path.
- every feature extension adds tests at the right layers using the same scenario naming and fixtures.

## Recommended test layers

### 1. Unit tests — default, offline, fast

Goal: validate pure logic with no VM, VPN, browser, or real BBC dependency.

Include:

- Rust unit tests in `radiobox-common`, `radiobox-voice`, and `radiobox-orchestrator`
- resolver unit tests with mocked browser/network dependencies
- future Python unit tests for `satellite/src/wakeword.py`

Required property:

- these must pass on a clean clone with only local dependencies installed

### 2. Contract tests — default, offline

Goal: validate boundaries between components without live infrastructure.

Include:

- orchestrator ↔ resolver HTTP contract tests
- MCP schema/response contract tests
- playback-state contract tests
- voice/tool schema tests

Required property:

- adding a new command, search path, or playback mode updates one contract surface and its tests in one place

### 3. Fixture-based end-to-end tests — default, offline

Goal: validate full user flows with deterministic fixtures.

Include:

- golden-WAV voice flows (`level4_e2e`, `level4_http_e2e`)
- mocked resolver journeys for CLI and HTTP orchestration
- future fixture-based wake-word dispatch tests

Required property:

- every core user capability has at least one scenario that starts with a user intent and ends with an asserted system outcome

### 4. Live VM integration tests — opt-in, UK VPN required

Goal: validate the real VM deployment shape and real BBC-facing behaviour.

Include:

- resolver live integration against deployed Fastify + Chromium + VPN
- orchestrator integration against live resolver and live Ollama where relevant
- wake-word fixture round-trip against the deployed VM
- deploy/idempotency verification scripts

Required property:

- these tests are gated by explicit environment flags and are never part of the default offline PR path

When running Tier 2 API calls, Tier 3 browser automation, or BBC Sounds playback, the VM must have the UK VPN enabled first.

### 5. Hardware-parity tests — scheduled/manual

Goal: validate the final Pi-shaped runtime from `DESIGN.md`.

Include:

- root netns ↔ `bbc` netns connectivity/isolation probes
- deployed service health and playback smoke tests on Pi
- wake-word live microphone and speaker loop

Required property:

- these can be slower and more manual, but they should reuse the same scenario set as VM live tests where possible

## Scenario-driven extension model

To keep feature work easy to extend, each new user-facing capability should add coverage in a consistent order:

1. **Unit/selection logic**
2. **Contract coverage**
3. **Fixture end-to-end coverage**
4. **Live VM scenario**

Each feature should be represented as a named scenario, for example:

- `search/additional-bbc-audio-source`
- `playback/tier3-historical-show`
- `voice/play-historical-programme`

For each scenario, the repo should eventually hold:

- expected input
- expected resolved content reference or playback action
- expected tier selection or fallback
- expected final playback/state outcome
- whether the scenario is offline-fixture, live-only, or both

This keeps a new search strategy or a historical Tier 3 show from becoming a one-off special case.

## What to change in the test harness

### Default local/PR command set

The default automated path should become:

1. `cargo test`
2. `cd resolver && npm run build`
3. `cd resolver && npm run test:unit`
4. `cd resolver && npm run test:integration:offline` or equivalent mocked/component suite
5. future: `cd satellite && pytest` for wake-word unit tests

This path must stay green with **no VM**, **no VPN**, **no BBC credentials**, and **no running resolver**.

### Live command set

The live automated path should become:

1. `cd resolver && RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=... npm run test:integration:live`
2. `RESOLVER_URL=... SOCKS_PROXY=... cargo test --test integration -- --nocapture --test-threads=1`
3. `cargo test -p radiobox-orchestrator --test level4_e2e --features live-pipeline -- --ignored`
4. `deploy/satellite/tests/wakeword-fixture-e2e.sh`
5. deploy verification/idempotency checks

This path should be documented as requiring:

- a running VM
- UK VPN connected in the VM
- BBC session state where needed
- live Chromium/CDP availability
- Ollama availability for live voice flows

### CI shape

Recommended CI lanes:

- **Lane A — fast offline PR**
  - Rust unit + contract + offline e2e
  - resolver build + offline tests
  - future satellite unit tests
- **Lane B — scheduled/manual live VM**
  - resolver live browser/BBC tests
  - orchestrator live integration
  - wake-word fixture e2e
- **Lane C — scheduled/manual hardware parity**
  - Pi smoke/regression suite once hardware is active

Only Lane A should block every PR by default.

## How this supports feature extensions

### Example: adding an additional BBC search path

Add:

- resolver unit tests for query formation, parsing, ranking, and fallback
- contract tests proving the orchestrator still receives the same logical result shape
- one offline scenario that proves the new search path wins or falls back correctly
- one live VM scenario that proves the new path works against BBC Sounds in practice

### Example: playing a historical Tier 3 show

Add:

- resolver unit tests for search-result selection and playable-item extraction
- a fixture scenario for the resolved programme identity and expected tier choice
- an orchestrator end-to-end scenario that starts from the user request and asserts final playback state
- a live VM scenario proving the historical programme still resolves with the real browser session

## Success criteria

This strategy is successful when:

- contributors can run one default command and get a trustworthy offline result
- live BBC/browser/VPN regressions are isolated to a dedicated live lane
- new features are added by extending shared scenarios, not inventing new ad hoc test styles
- the suite mirrors the architecture in `DESIGN.md`, especially the orchestrator/root-netns and resolver/`bbc`-netns split
- CI gives fast PR feedback while still preserving real end-to-end confidence
