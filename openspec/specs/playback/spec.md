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

### Requirement: Resolver supports POST /unpause to unpause playback

The resolver SHALL expose a `POST /unpause` endpoint that unpauses the current mpv playback via IPC (`set_property pause false`). The endpoint SHALL return a JSON envelope matching the shape of the existing `/pause` response (`{state, title?, source?, tier?, position_s?, duration_s?}`).

The endpoint name is deliberately `/unpause` (not `/resume`) to avoid colliding with the semantically different `playback_control/resume` MCP action, which re-resolves content via `resolve::play`. `/unpause` is a pure mpv IPC unpause — no resolution, no new playback session.

#### Scenario: Unpause unpauses paused playback

- **WHEN** mpv is paused (playback state is `paused`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver sends `set_property pause false` via mpv IPC
- **AND** waits up to 200 ms for the property-change event to arrive
- **AND** returns HTTP 200 with `{state: "playing", title: "<current title>", ...}`

#### Scenario: Unpause is a no-op when nothing is playing

- **WHEN** no mpv process is active (playback state is `idle`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver returns HTTP 200 with `{state: "idle"}`
- **AND** does not throw an error
- **AND** does not attempt to send an IPC command

#### Scenario: Unpause is a no-op when already playing

- **WHEN** mpv is already playing (playback state is `playing`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver returns HTTP 200 with `{state: "playing", title: "<current title>"}`
- **AND** does not throw an error
- **AND** does not send a redundant IPC command

#### Scenario: Live radio unpause after a long pause may skip to live edge

- **WHEN** an HLS live-radio stream has been paused longer than the playlist's segment retention window (typically 6–18 s for BBC streams)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver sends the unpause IPC command
- **AND** mpv resumes from the closest available segment, which may be the live edge rather than the paused position
- **AND** the resolver returns HTTP 200 with the resulting `{state, title, ...}` envelope rather than treating segment loss as an error

### Requirement: Orchestrator exposes POST /listening/start for external pause orchestration

The orchestrator SHALL expose a `POST /listening/start` endpoint that the satellite calls before opening its capture window. The endpoint SHALL delegate to the resolver's `/pause` and return `{paused: true}` if audio was paused, or `{paused: false}` if no audio was playing (no-op). This endpoint SHALL NOT require a request body and SHALL respond within the orchestrator's standard resolver-call timeout.

#### Scenario: /listening/start pauses active playback

- **WHEN** the resolver is playing audio
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator calls `resolve::pause()` which POSTs to the resolver's `/pause`
- **AND** returns HTTP 200 with `{ok: true, paused: true, state: "paused", ...}` echoing the resolver's envelope

#### Scenario: /listening/start returns paused false when nothing is playing

- **WHEN** the resolver has no active playback (state is `idle`)
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator calls `resolve::pause()` which is a no-op on the resolver
- **AND** returns HTTP 200 with `{ok: true, paused: false, state: "idle"}`

#### Scenario: /listening/start handles resolver unreachable gracefully

- **WHEN** the resolver is unreachable
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator returns HTTP 503 with an error envelope `{ok: false, error: {kind: "resolver_unreachable", ...}}`
- **AND** the satellite is expected to log the failure and proceed with capture (see `audio-duck-on-wake` capability for the satellite-side scenario)

### Requirement: Orchestrator implicitly unpauses after voice pipeline completes

The orchestrator's `POST /listen` handler SHALL call `resolve::unpause()` at the tail of the request, after `execute_voice_resolved_command` (and any TTS `speak` call inside it) has returned, UNLESS the resolved command falls into the no-unpause guard set.

The no-unpause guard set is:
- `Playback(Stop)` — user explicitly killed playback
- `Playback(Pause)` — user explicitly held playback
- `Playback(Resume)` — re-resolves and re-plays via `resolve::play`; old paused mpv is replaced
- `LiveStation(_)`, `Podcast(_)`, `Programme(_)`) — a new mpv process is started by the play path; old paused mpv is replaced

All other resolved commands (`Search`, `NowPlaying`, `Playback(VolumeUp/VolumeDown/Next/Previous)`) SHALL trigger the implicit unpause.

#### Scenario: Implicit unpause runs after Search command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `Search("documentaries about space")`
- **AND** `/listening/start` was called earlier (audio was paused)
- **THEN** the orchestrator runs the search and any TTS readback
- **AND** calls `resolve::unpause()` at the tail of `post_listen`
- **AND** the `/listen` response is returned to the satellite

#### Scenario: Implicit unpause is skipped after Stop command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `Playback(Stop)`
- **AND** `/listening/start` was called earlier
- **THEN** the orchestrator executes the stop via `resolve::stop()`
- **AND** does NOT call `resolve::unpause()`
- **AND** playback remains stopped

#### Scenario: Implicit unpause is skipped after a new Play command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `LiveStation("bbc_radio_fourfm")`
- **AND** `/listening/start` was called earlier
- **THEN** the orchestrator executes the play via `resolve::play()`
- **AND** does NOT call `resolve::unpause()`
- **AND** the new playback starts via the normal `/play` path

#### Scenario: Implicit unpause failure is logged and swallowed

- **WHEN** the orchestrator calls `resolve::unpause()` at the tail of `post_listen`
- **AND** the resolver is unreachable or returns a non-2xx response
- **THEN** the orchestrator logs a warning at WARN level including the resolver error
- **AND** does NOT change the `/listen` response shape or status
- **AND** the `/listen` response still returns the resolved-command result with `ok: true`
- **AND** audio remains in its paused state (user-recoverable via a subsequent voice command)