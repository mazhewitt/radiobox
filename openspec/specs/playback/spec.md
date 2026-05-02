# playback Specification

## Purpose
Defines the playback architecture where the orchestrator delegates all playback to the resolver via HTTP endpoints. The orchestrator holds no stream URLs, no BBC cookies, and no tier-selection logic on the playback path. CI dry-run mode is controlled by `RADIOBOX_DRY_RUN=true`.

## Requirements

### Requirement: Orchestrator delegates all playback to the resolver

The orchestrator SHALL delegate all playback operations to the resolver via the resolver's `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` endpoints. The orchestrator SHALL hold no stream URLs, no BBC cookie material, and no tier-selection logic on the playback path. The orchestrator SHALL NOT spawn mpv, ssh-shell out to a remote mpv, or fetch stream segments. The orchestrator's MCP `play_*`/`now_playing`/`playback_control` handlers SHALL forward to the corresponding resolver endpoints and map the resolver's response envelope into the existing slice-5 MCP envelope.

#### Scenario: Orchestrator has no playback target enum or mpv invocation

- **WHEN** an operator runs `git grep -n 'PlaybackTarget\|LocalMpv\|VmMpv\|spawn_mpv\|exec.*mpv' crates/radiobox-orchestrator/src/`
- **THEN** there are no matches outside of test or migration-stub files
- **AND** `crates/radiobox-orchestrator/src/playback.rs` and `crates/radiobox-orchestrator/src/playback/` do not exist as production code

#### Scenario: play_live_radio forwards to resolver /play

- **WHEN** an MCP client POSTs `{ "station": "radio4", "heard_text": "..." }` to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator POSTs `{ "kind": "live_radio", "name": "radio4" }` to the resolver's `/play`
- **AND** the orchestrator forwards the resolver's response envelope into the MCP envelope's `result` field
- **AND** the orchestrator's MCP envelope does not contain a stream URL

#### Scenario: playback_control forwards pause/stop to resolver

- **WHEN** an MCP client POSTs `{ "action": "pause" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/pause`
- **AND** the orchestrator forwards the resolver's response into the MCP envelope
- **WHEN** an MCP client POSTs `{ "action": "stop" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/stop`

#### Scenario: now_playing reads resolver /state

- **WHEN** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator GETs the resolver's `/state`
- **AND** maps the body into the MCP envelope's `result` field
- **AND** the response shape includes `state`, `title`, `position_s`, `duration_s`, `source` — but no `stream_url`

### Requirement: DryRun is a config flag at the resolver-client call site

The orchestrator SHALL recognise `RADIOBOX_DRY_RUN=true` as a CI/test mode that short-circuits the resolver-client call. When set, the orchestrator SHALL NOT make outbound HTTP calls to the resolver for `/play`/`/pause`/`/stop`/`/state` and SHALL return synthetic envelopes representing successful playback. The dry-run mode SHALL replace the slice-5 `RADIOBOX_PLAYBACK_TARGET=dryrun` selector.

#### Scenario: RADIOBOX_DRY_RUN=true short-circuits resolver calls

- **WHEN** the orchestrator starts with `RADIOBOX_DRY_RUN=true`
- **AND** an MCP client POSTs to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator does NOT make an HTTP call to the resolver
- **AND** the response envelope is `{ "ok": true, "tool": "play_live_radio", "result": { "state": "playing", "title": "<dry-run>", ... }, "error": null }`

#### Scenario: RADIOBOX_DRY_RUN unset behaves as the live path

- **WHEN** the orchestrator starts without `RADIOBOX_DRY_RUN` (or with it set to anything other than `true`)
- **THEN** all MCP playback handlers make live HTTP calls to the resolver

### Requirement: Pipeline regression test gates CI

The repository SHALL include an integration test at `crates/radiobox-orchestrator/tests/level4_e2e.rs` that exercises the WAV → intent → resolve → playback pipeline against the `DryRun` target for a curated golden set of WAV files drawn from `sounds/`. This test MUST run in CI and MUST fail the build on a regression.

#### Scenario: Offline CI run against stubbed fixtures

- **WHEN** `cargo test -p radiobox-orchestrator --test level4_e2e` is invoked without `--features live-pipeline`
- **THEN** the test runs without network, without Ollama, and without the VM, using on-disk snapshots for voice-model and MediaSelector responses
- **AND** asserts the expected `(tool, entity)` pair for each golden WAV
- **AND** asserts a non-empty stream URL for cases that resolve to a stream
- **AND** asserts an error path (no tool call) for the refusal case

#### Scenario: Live developer run against real endpoints

- **WHEN** `cargo test -p radiobox-orchestrator --test level4_e2e --features live-pipeline` is invoked
- **AND** Ollama is running locally and `SOCKS_PROXY` is configured
- **THEN** the test uses the real voice model and the real MediaSelector API
- **AND** performs a live HEAD against each resolved stream URL
- **AND** asserts the same `(tool, entity)` and URL-present invariants as the offline run

#### Scenario: Regression fails loudly

- **WHEN** any golden WAV no longer resolves to its expected `(tool, entity)` pair
- **OR** a resolved URL's HEAD returns an unexpected status under `DryRun`
- **THEN** the test fails with the offending WAV, the actual vs expected tool/entity, and the URL status

### Requirement: Laptop dev VM playback is audible without a host-audio relay

The canonical macOS laptop development path SHALL support audible VM-side playback from the laptop speaker when the orchestrator uses the `vm` playback target. The VM SHALL expose a guest-local audio backend to the playback process running inside the guest, and the path SHALL NOT depend on a TCP-forwarded audio server, a host-local mpv process, or any other host-side playback shim. The same guest-local audio backend SHALL be consumable by the `bbc`-resident playback process or container used for UK-routed playback, so Tier 3 exclusives can be exercised in the laptop dev environment without leaving the target topology.

#### Scenario: VM playback is audible on the laptop speaker

- **WHEN** an operator runs `radiobox play radio4` with `RADIOBOX_PLAYBACK_TARGET=vm` against the canonical Lima-managed laptop guest
- **THEN** the VM-side playback process starts successfully
- **AND** audible output is produced on the laptop speaker via the guest-local audio backend
- **AND** no TCP audio tunnel or separate host-local playback process is required

#### Scenario: BBC-routed playback uses the same guest-local audio backend

- **WHEN** the laptop dev environment plays content that must be consumed from the `bbc` network namespace
- **THEN** the playback process or container inside `bbc` uses the same guest-local audio backend as other VM-side playback
- **AND** audible output is produced on the laptop speaker without bypassing the `bbc` namespace

#### Scenario: Verification fails loudly when the guest audio backend is missing

- **WHEN** provisioning or verification runs against the canonical Lima-managed laptop guest
- **AND** the guest has no usable local audio backend for VM-side playback
- **THEN** the verification step exits non-zero
- **AND** the failure message names the missing guest audio prerequisite
- **AND** the workflow does not silently fall back to a TCP audio relay

### Requirement: Voice stop E2E verifies resolver-owned playback termination

The deployed test suite SHALL include an end-to-end check that starts playback through the voice audio path and stops it through a second voice audio command, proving that playback-control `stop` reaches resolver-owned playback and leaves no active playback process.

#### Scenario: Lima fixture play then stop reaches idle state

- **WHEN** the operator runs the voice stop E2E against the Lima deploy target
- **AND** the test posts `sounds/play-desert-island-discs.wav` to orchestrator `/listen`
- **AND** resolver `/state` reports `playing`
- **AND** the test posts `sounds/stop.wav` to orchestrator `/listen`
- **THEN** the orchestrator response reports `tool` equal to `playback_control`
- **AND** the response result reports action `stop`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the resolver runtime has no active mpv playback process for the previous content

#### Scenario: UTM fixture play then stop uses the same assertions

- **WHEN** the operator runs the same voice stop E2E against the UTM deploy target through `VM_PROVIDER=ssh`
- **THEN** the test performs the same play, state, stop, state, and mpv-process assertions used for Lima
- **AND** any failure output identifies whether playback failed to start, the stop command failed to resolve, resolver `/stop` failed, or mpv remained active
