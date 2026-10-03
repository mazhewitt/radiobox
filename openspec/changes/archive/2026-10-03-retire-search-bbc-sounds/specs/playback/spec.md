## MODIFIED Requirements

### Requirement: Orchestrator delegates all playback to the resolver

The orchestrator SHALL delegate all **BBC** playback operations to the resolver via the resolver's `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` endpoints. The orchestrator SHALL hold no BBC stream URLs, no BBC cookie material, and no tier-selection logic on the BBC playback path. The orchestrator SHALL NOT spawn mpv, ssh-shell out to a remote mpv, or fetch BBC stream segments. The orchestrator's MCP `play_live_radio`, `play_audio`, and BBC-routed `now_playing` / `playback_control` handlers SHALL forward to the corresponding resolver endpoints and map the resolver's response envelope into the existing slice-5 MCP envelope.

Spotify playback is OUT OF SCOPE for this requirement. Spotify operations are owned by the orchestrator's in-process Spotify Web API client and a separate librespot Quadlet container; the resolver is not involved in Spotify search, play, pause, resume, or now-playing. See the `spotify-playback` and `playback` Spotify-routing requirements for the Spotify path.

#### Scenario: Orchestrator has no BBC playback target enum or mpv invocation

- **WHEN** an operator runs `git grep -n 'PlaybackTarget\|LocalMpv\|VmMpv\|spawn_mpv\|exec.*mpv' crates/radiobox-orchestrator/src/`
- **THEN** there are no matches outside of test or migration-stub files
- **AND** `crates/radiobox-orchestrator/src/playback.rs` and `crates/radiobox-orchestrator/src/playback/` do not exist as production code

#### Scenario: play_live_radio forwards to resolver /play

- **WHEN** an MCP client POSTs `{ "station": "radio4", "heard_text": "..." }` to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator POSTs `{ "kind": "live_radio", "name": "radio4" }` to the resolver's `/play`
- **AND** the orchestrator forwards the resolver's response envelope into the MCP envelope's `result` field
- **AND** the orchestrator's MCP envelope does not contain a stream URL

#### Scenario: playback_control forwards pause/stop to resolver when current provider is BBC

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client POSTs `{ "action": "pause" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/pause`
- **AND** the orchestrator forwards the resolver's response into the MCP envelope
- **WHEN** `current_provider == Bbc`
- **AND** an MCP client POSTs `{ "action": "stop" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/stop`

#### Scenario: now_playing reads resolver /state when current provider is BBC

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator GETs the resolver's `/state`
- **AND** maps the body into the MCP envelope's `result` field
- **AND** the response shape includes `state`, `title`, `position_s`, `duration_s`, `source` — but no `stream_url`
