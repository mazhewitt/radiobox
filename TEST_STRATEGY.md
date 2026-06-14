# Radiobox automated test strategy

This document defines how Radiobox should validate changes from fast offline unit tests through live end-to-end runs, using the architecture described in [DESIGN.md](./DESIGN.md).

For the concrete laptop command, target ownership rules, and required environment variables, see [deploy/TESTING.md](./deploy/TESTING.md).

## Architecture under test

Radiobox has three main runtime areas:

- **Rust workspace** — shared mappings, voice/tool resolution, orchestrator HTTP + CLI + MCP surface
- **Resolver (`resolver/`)** — Node/TypeScript service that owns Tier 1 RSS, Tier 2 BBC APIs, Tier 3 Playwright/Chromium resolution, and playback
- **Satellite / deploy path** — Python wake-word service plus shell-based provisioning and deployed fixture checks
- **TTS (`tts/`)** — Piper HTTP wrapper and local audio output path

The current runtime is VM-centred; the target runtime in `DESIGN.md` is Pi-centred. Both are expected to share the same service topology:

- **root netns** for orchestrator, wake-word, Piper/TTS, MCP, LAN access, Ollama access, sshd, and management traffic
- **bbc netns** for resolver, Chromium, mpv, BBC session state, and UK-routed access
- **Gluetun** owns the `bbc` netns, terminates the NordVPN WireGuard tunnel, and enforces the kill-switch
- **resolver** joins Gluetun's network namespace, owns all content tiers, and owns mpv playback
- **orchestrator** stays thin: it sends logical `play(content_ref)`, `pause`, `stop`, and `state` requests and never handles BBC stream URLs
- **wake-word** starts the user-facing flow by POSTing captured audio to the orchestrator `/listen` endpoint
- **Ollama** is the single LAN inference dependency

The test strategy must validate both the **logical contract boundaries** and the **split-network deployment shape**. The non-negotiable design invariants under test are:

- stream URLs never leave the `bbc` netns except through the resolver's local operator/debug side door
- root netns can reach Ollama and management endpoints, but does not run the VPN
- `bbc` netns reaches BBC through Gluetun and does not fall back to direct egress if the tunnel drops
- resolver, Chromium, BBC session state, MediaSelector calls, and mpv playback stay co-located in `bbc`
- current VM control may use Gluetun's loopback-published resolver HTTP port, while the target Pi contract is unix-socket IPC; tests should assert logical behaviour, not bake in stream-URL handoff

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
- **The deployed VM now mirrors the target split better than the old laptop-centred flow.**
  - Gluetun owns the `bbc` namespace.
  - resolver and Chromium join Gluetun's namespace.
  - orchestrator and Piper run in root netns as Quadlet-managed services.
  - resolver is currently exposed to orchestrator through Gluetun's loopback publish at `127.0.0.1:3000`; target state remains unix-socket IPC.
- **Resolver also has an always-live suite.**
  - `tests/integration/bbc-sounds.integration.test.ts` assumes a running resolver at `RESOLVER_URL` (default `http://localhost:3000`), plus VM, VPN, Chromium, and BBC login/session state.
  - Because it is not gated, `npm test` currently fails on a normal developer machine with no running service.
- **Satellite coverage is thin.**
  - There are deploy-side shell checks such as `deploy/satellite/tests/wakeword-fixture-e2e.sh`.
  - There are no committed Python unit tests for `satellite/src/wakeword.py`.
- **CI coverage is narrow.**
  - `.github/workflows/ci.yml` currently runs only `cargo test -p radiobox-orchestrator --test level4_e2e`.

### Current laptop pipeline

`make test-all` = **local + Fusion VM**. Local runs `cargo test`, `npm run build`, `npm test`, and Python deploy tests. The Fusion VM runs the full wake-word/audio fixture suite, playback end-to-end scripts, and resolver Tier 1 RSS live integration against the Fusion VM resolver.

`make test-from-scratch-deployment` is a separate, explicit target that provisions a disposable Lima instance from scratch, applies `bootstrap.yml`, verifies the Quadlet stack, and tears down. Run it when `deploy/ansible/**`, `deploy/vm/bootstrap_lima_vm.py`, or Quadlet unit files change.

The Fusion VM is developer-managed and never re-bootstrapped by the harness. Lima is used only for the from-scratch deployment validation target.

For the full runbook, see [deploy/TESTING.md](./deploy/TESTING.md).

### Current-state problems

- The default resolver test entry point mixes **offline** and **live** concerns.
- The suite does not yet reflect the full architecture in `DESIGN.md`: root netns, `bbc` netns, resolver playback ownership, wake-word dispatch, and deploy shape are tested in separate, inconsistent ways.
- Feature work is not driven by a shared scenario model, so extending Tier 2/Tier 3 behaviours risks adding one-off tests instead of reusable coverage.

## Target state

The target state is a **layered, scenario-driven test system**. Each layer answers one question and only depends on layers beneath it:

1. Does each component's internal logic work in isolation?
2. Does each component behave correctly when its external dependencies are mocked?
3. Does each real infrastructure or service layer work against the real thing it depends on?
4. Do composed live services work together across the Radiobox boundaries?
5. Does the whole product work from wake word to playback?

In the target state:

- `test-all` runs every **offline** check needed for PR confidence on a clean clone.
- `test-live-vm` runs every **live** check that requires the VM, UK VPN, BBC session, Chromium, Ollama, and playback stack.
- live tests are **opt-in** locally and in CI, never part of the default offline path.
- every feature extension adds tests at the right layers using the same scenario naming and fixtures.
- failures identify the broken layer instead of forcing the developer to debug the whole stack at once.

## Recommended test layers

### 1. Isolated unit tests — default, offline, fast

Goal: validate each component's internal logic with no process boundary, VM, VPN, browser, Ollama, or real BBC dependency.

Include:

- Rust unit tests in `radiobox-common`, `radiobox-voice`, and `radiobox-orchestrator`
- resolver unit tests for routing, tier selection, query formation, parsing, ranking, playback state, browser lifecycle decisions, and fallback logic
- future Python unit tests for `satellite/src/wakeword.py`
- shell/deploy helper unit tests where logic can be exercised without a VM

Required property:

- each component can be tested alone with only local language/toolchain dependencies installed

### 2. Mocked component tests — default, offline

Goal: validate one Radiobox component as a running component while all external endpoints are mocked.

Include:

- resolver component tests against mocked BBC endpoints for Tier 1 RSS, Tier 2 MediaSelector/RMS, Tier 3 BBC Sounds pages, auth/session redirects, and playback process control
- orchestrator component tests against mocked resolver, mocked Ollama, and mocked Piper/TTS where relevant
- wake-word component tests against mocked microphone/audio input and mocked orchestrator HTTP endpoint
- MCP and CLI component tests against mocked orchestrator dependencies

Required property:

- a component's public API and behaviour can be tested without starting the real upstream services it depends on
- the mocks are owned by the tests and express Radiobox's expected dependency contracts, not incidental implementation details
- orchestrator-facing mocks accept and return logical content/playback state only; they must not require BBC stream URLs

### 3. Single-layer live integration tests — opt-in

Goal: validate one real live layer at a time so infrastructure failures are isolated before composed service tests run.

Include:

- **Gluetun/VPN against BBC**: prove the `bbc` netns is bound to the live Gluetun container, has UK egress, can reach BBC through the tunnel, has no unintended LAN path, and the kill-switch prevents fallback egress
- **Resolver Tier 1 against real BBC RSS**: prove podcast RSS resolution works through the deployed resolver path
- **Resolver Tier 2 against real BBC APIs**: prove MediaSelector/RMS calls work from inside the `bbc` netns with the expected cookies/session state
- **Resolver Tier 3 against real BBC Sounds + Chromium**: prove browser search/navigation/playable-item extraction works with the real Chromium session
- **Resolver playback against real mpv/audio backend**: prove play/stop/state transitions work without involving the orchestrator, and prove mpv is launched from the resolver side of the boundary
- **Ollama voice understanding against the local model endpoint**: prove the model endpoint is reachable and returns the expected tool intent for known prompts
- **Piper/TTS against local audio mode**: prove `/speak` works with the configured ALSA or null backend without involving wake-word or resolver

Required property:

- each test has exactly one real external or infrastructure dependency under examination
- these tests are gated by explicit environment flags and are never part of the default offline PR path
- BBC URLs observed during debug/inspection must remain resolver-local and must not become an orchestrator or MCP contract

When running BBC-facing Tier 2 API calls, Tier 3 browser automation, or BBC Sounds playback, the VM must have the UK VPN enabled first.

### 4. Composed live integration tests — opt-in

Goal: validate live service boundaries after the individual live layers are known to work.

Include:

- orchestrator against real Ollama with mocked resolver, to prove voice/tool selection without BBC dependency
- orchestrator against real resolver with mocked Ollama, to prove playback dispatch and state handling without model variability
- orchestrator against real Ollama and real resolver, where resolver uses real BBC, Chromium, Gluetun, and playback stack
- orchestrator against real Piper/TTS for `/say` and spoken response paths, with resolver mocked unless playback is the scenario under test
- deploy/idempotency verification scripts that prove the running VM has the expected Quadlet/systemd topology

Required property:

- failures should point to a Radiobox boundary: orchestrator ↔ Ollama, orchestrator ↔ resolver, resolver ↔ BBC/browser/playback, or deploy/runtime wiring
- tests should tolerate the current VM transport (`127.0.0.1:3000` loopback HTTP via Gluetun publish) while asserting the target logical contract (`play(content_ref)` and canonical `state()`)

### 5. End-to-end wake-word tests — opt-in, live

Goal: validate the full product path from wake word/audio input through voice interpretation, orchestration, resolution, playback, and stop/state handling.

Include:

- wake-word fixture round-trip against the deployed VM
- wake-word stop fixture e2e against an active playback session
- `/listen` fixture replay using known WAVs, including `source=wakeword` metadata where applicable
- spoken confirmation/error paths through Piper when TTS is enabled
- future live microphone and speaker loop tests on Pi hardware

Required property:

- these tests run only after the lower live layers pass, because they intentionally exercise the whole stack and are therefore the slowest and hardest to diagnose

### 6. Hardware-parity tests — scheduled/manual

Goal: validate the final Pi-shaped runtime from `DESIGN.md`.

Include:

- root netns ↔ `bbc` netns connectivity/isolation probes
- deployed service health and playback smoke tests on Pi
- wake-word live microphone and speaker loop
- device passthrough checks for `/dev/snd`, microphone input, and container user audio permissions
- confirmation that the same Quadlet/container topology used in the VM runs on Pi

Required property:

- these can be slower and more manual, but they should reuse the same scenario set as VM live tests where possible

## Scenario-driven extension model

To keep feature work easy to extend, each new user-facing capability should add coverage in a consistent order:

1. **Isolated unit coverage**
2. **Mocked component coverage**
3. **Single-layer live integration coverage, when the feature touches BBC, VPN, browser, playback, or Ollama behaviour**
4. **Composed live integration coverage, when the feature crosses component boundaries**
5. **Wake-word e2e coverage, when the user-visible behaviour starts from spoken input**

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
4. `cd resolver && npm run test:component` or equivalent mocked-BBC component suite
5. `cargo test -p radiobox-orchestrator --test level4_e2e` and other offline orchestrator/component fixtures that mock resolver and Ollama
6. future: `cd satellite && pytest` for wake-word unit and mocked-component tests

This path must stay green with **no VM**, **no VPN**, **no BBC credentials**, and **no running resolver**.

### Live command set

The live automated path should run in dependency order:

1. Gluetun/VPN readiness against BBC: prove UK egress, BBC reachability, and kill-switch behaviour for the `bbc` netns.
2. Resolver Tier 1 live integration: real BBC RSS through deployed resolver.
3. Resolver Tier 2 live integration: real BBC MediaSelector/RMS through Gluetun with required session state.
4. Resolver Tier 3 live integration: real BBC Sounds browser path through Chromium in the `bbc` netns.
5. Resolver playback live integration: play/stop/state against real mpv/audio backend.
6. Ollama live integration: known prompts produce expected tool intents against the configured local model endpoint.
7. Orchestrator composed live integration: orchestrator against real Ollama and real resolver, with resolver using real BBC and playback stack.
8. Wake-word e2e: `deploy/satellite/tests/wakeword-fixture-e2e.sh` and `deploy/satellite/tests/wakeword-stop-fixture-e2e.sh`.
9. Deploy verification/idempotency checks.

Representative commands:

1. `deploy/satellite/verify.sh` for deployed service and network-shape checks
2. `cd resolver && RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=... npm run test:integration:live`
3. `RESOLVER_URL=... OLLAMA_BASE_URL=... cargo test --test integration -- --nocapture --test-threads=1`
4. `cargo test -p radiobox-orchestrator --test level4_e2e --features live-pipeline -- --ignored`
5. `deploy/satellite/tests/play-stop-fixture-e2e.sh`
6. `deploy/satellite/tests/wakeword-fixture-e2e.sh`
7. `deploy/satellite/tests/wakeword-stop-fixture-e2e.sh`

This path should be documented as requiring:

- a running VM
- UK VPN connected in the VM
- BBC session state where needed
- live Chromium/CDP availability
- Ollama availability for live voice flows
- working audio backend or explicit null-audio mode, depending on the scenario

### CI shape

Recommended CI lanes:

- **Lane A — fast offline PR**
  - isolated unit tests for Rust, resolver, and future satellite code
  - mocked component tests for resolver against mocked BBC
  - mocked component tests for orchestrator against mocked resolver/Ollama
  - offline fixtures and contract tests
- **Lane B — scheduled/manual live VM**
  - Gluetun/VPN readiness against BBC
  - resolver live Tier 1, Tier 2, Tier 3, and playback tests
  - Ollama live intent tests
  - orchestrator composed live integration with real resolver and Ollama
  - wake-word fixture e2e and stop e2e
- **Lane C — scheduled/manual hardware parity**
  - Pi smoke/regression suite once hardware is active

Only Lane A should block every PR by default.

## How this supports feature extensions

### Example: adding an additional BBC search path

Add:

- resolver unit tests for query formation, parsing, ranking, and fallback
- resolver mocked-component tests proving the new path wins or falls back correctly against mocked BBC responses
- orchestrator mocked-component tests proving the orchestrator still receives the same logical playback/search result shape and never needs a stream URL
- a single-layer live resolver scenario proving the new path works against BBC Sounds in practice
- a composed live scenario only if the orchestration behaviour changes

### Example: playing a historical Tier 3 show

Add:

- resolver unit tests for search-result selection and playable-item extraction
- resolver mocked-component tests for the resolved programme identity, expected tier choice, and mocked Chromium/BBC Sounds page shape
- an orchestrator mocked-component scenario that starts from the user request and asserts final logical playback state
- a single-layer live resolver scenario proving the historical programme still resolves with the real browser session
- a composed live orchestrator scenario proving real Ollama plus real resolver can play the programme
- a wake-word fixture scenario if the spoken phrasing is part of the feature

## Success criteria

This strategy is successful when:

- contributors can run one default command and get a trustworthy offline result
- live BBC/browser/VPN regressions are isolated to a dedicated live lane
- new features are added by extending shared scenarios, not inventing new ad hoc test styles
- the suite mirrors the architecture in `DESIGN.md`, especially the orchestrator/root-netns and resolver/`bbc`-netns split
- tests protect the core design rule that BBC stream URLs, browser session state, and playback stay inside the resolver/`bbc` side of the system
- CI gives fast PR feedback while still preserving real end-to-end confidence
