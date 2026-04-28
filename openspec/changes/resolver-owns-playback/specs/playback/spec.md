## ADDED Requirements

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

## REMOVED Requirements

### Requirement: Selectable playback target

**Reason**: The orchestrator has no playback responsibility after slice 7. The `RADIOBOX_PLAYBACK_TARGET` env var, the `PlaybackTarget` enum, and all three target variants (`local`, `vm`, `dry_run`) are deleted. CI dry-run mode migrates to `RADIOBOX_DRY_RUN=true` per the new "DryRun is a config flag at the resolver-client call site" requirement above.

**Migration**: Operators using `RADIOBOX_PLAYBACK_TARGET=dryrun` SHALL set `RADIOBOX_DRY_RUN=true` instead. Operators using `RADIOBOX_PLAYBACK_TARGET=vm` SHALL remove the env var entirely — VM-side mpv is now the resolver's responsibility and runs unconditionally on the canonical playback path. Operators using `RADIOBOX_PLAYBACK_TARGET=local` (the laptop-side mpv path) SHALL remove the env var and the laptop-side `ssh -L`-wrapped invocation; the laptop has no playback path after slice 7 and audio plays where the resolver runs.

### Requirement: Local mpv target proxies UK-geo content through SOCKS when required

**Reason**: The `LocalMpv` target is deleted. The slice-2 SOCKS shim that supported it is also deleted. The laptop has no playback path; audio plays where the resolver runs.

**Migration**: None — the `LocalMpv` target had no callers outside the orchestrator's playback enum, and that enum is gone.

### Requirement: Local mpv target verifies mpv is installed

**Reason**: The `LocalMpv` target is deleted. mpv is installed inside the resolver container (where playback now happens), and the resolver's Containerfile build step asserts the binary is on PATH.

**Migration**: None — verification of mpv's presence moves from the orchestrator's runtime check to the resolver's image build, where it is enforced at deploy time rather than at request time.
