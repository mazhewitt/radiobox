## MODIFIED Requirements

### Requirement: Orchestrator delegates all playback to the resolver

The orchestrator SHALL delegate all **BBC** playback operations to the resolver via the resolver's `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` endpoints. The orchestrator SHALL hold no BBC stream URLs, no BBC cookie material, and no tier-selection logic on the BBC playback path. The orchestrator SHALL NOT spawn mpv, ssh-shell out to a remote mpv, or fetch BBC stream segments. The orchestrator's MCP `play_live_radio`, `play_audio`, `search_bbc_sounds`, and BBC-routed `now_playing` / `playback_control` handlers SHALL forward to the corresponding resolver endpoints and map the resolver's response envelope into the existing slice-5 MCP envelope.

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

## ADDED Requirements

### Requirement: Orchestrator tracks `current_provider` and switches on successful dispatch

The orchestrator SHALL hold a single `current_provider` value of type `Provider { Bbc, Spotify }` in shared application state. Its initial value at boot SHALL be `Provider::Bbc`. It SHALL be written only by the success path of a content-provider skill's dispatch — Spotify's `play_spotify` tool success sets it to `Spotify`; any BBC dispatch success (live-station claim, scoped BBC dispatch) sets it to `Bbc`. The value SHALL NOT be persisted to disk; a container restart returns to the default. The value SHALL NOT be written by `playback_control` (stop, pause, resume) — stopping one provider does not switch the system to the other.

The value SHALL be readable by `playback_control` and `now_playing` for backend routing, and SHALL be recorded on every activations-buffer entry alongside `route_path` for observability.

#### Scenario: Successful Spotify dispatch sets current_provider

- **WHEN** `SpotifySkill::dispatch` calls `play_spotify(query="jazz")` and the Spotify Web API responds 204
- **THEN** `current_provider` is set to `Provider::Spotify`
- **AND** the activations-buffer entry for this turn records `current_provider = spotify`

#### Scenario: Successful BBC dispatch sets current_provider

- **WHEN** a BBC live-station claim succeeds (e.g. "play Radio 4" → mpv playback starts)
- **THEN** `current_provider` is set to `Provider::Bbc`
- **WHEN** a scoped BBC dispatch succeeds (e.g. "play More or Less" → resolver `/play` returns success)
- **THEN** `current_provider` is set to `Provider::Bbc`

#### Scenario: Stop does not switch the provider

- **WHEN** `current_provider == Spotify`
- **AND** the user utters "stop"
- **THEN** `playback_control` issues the Spotify pause API call
- **AND** `current_provider` remains `Provider::Spotify` after the stop completes
- **AND** the next "stop" while idle is a no-op pause against Spotify (tolerable)

#### Scenario: Container restart returns to BBC default

- **WHEN** the orchestrator container is restarted
- **THEN** `current_provider` initialises to `Provider::Bbc`
- **AND** the first stop/pause/resume after restart routes to the BBC backend (a no-op if no BBC playback is active)

### Requirement: playback_control routes by current_provider

The orchestrator's `playback_control` handler SHALL branch on `current_provider`. When `Spotify`, stop and pause SHALL call `PUT /v1/me/player/pause` on the named librespot device via the Spotify Web API client; resume SHALL call `PUT /v1/me/player/play` (with no body) to resume the same context. When `Bbc`, the handler retains today's resolver-delegated behaviour (covered by the modified requirement above).

Spotify has no separate "stop" semantics distinct from "pause"; for the Spotify branch, both `action: "stop"` and `action: "pause"` SHALL map to `PUT /v1/me/player/pause`.

#### Scenario: Pause while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "pause" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator does NOT call the resolver `/pause`
- **AND** the orchestrator calls `PUT /v1/me/player/pause` on the named "Radiobox" device
- **AND** the response envelope reports the Spotify Web API outcome

#### Scenario: Stop while current provider is Spotify maps to pause

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "stop" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `PUT /v1/me/player/pause` (NOT an `mpv stop` against the resolver)
- **AND** the envelope reports the pause outcome
- **AND** `current_provider` remains `Provider::Spotify`

#### Scenario: Resume while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "resume" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator calls `PUT /v1/me/player/play` with no body (resume the existing context)

#### Scenario: Spotify Connect device disappears during pause

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client POSTs `{ "action": "pause" }`
- **AND** the Spotify Web API returns 404 (no active device)
- **THEN** the orchestrator returns a spoken response: "The kitchen speaker isn't online for Spotify."
- **AND** `current_provider` is NOT changed

### Requirement: now_playing reads from current_provider

The orchestrator's `now_playing` handler SHALL branch on `current_provider`. When `Spotify`, the handler SHALL call `GET /v1/me/player/currently-playing` on the Spotify Web API and map the response into the standard MCP envelope. When `Bbc`, the handler retains today's behaviour of reading from the resolver's `/state` endpoint.

The MCP envelope shape returned for Spotify-sourced now-playing SHALL include `state`, `title`, `position_s`, `duration_s`, and `source = "spotify"`. It SHALL NOT include a `stream_url` field (no URL is involved on the Spotify path).

When the Spotify branch resolves to `state = "playing"` (i.e. a track is actively streaming), the handler SHALL NOT attach a spoken TTS confirmation to the envelope. librespot holds the ALSA sink exclusively (or, on Pi, shares it via dmix but the music is itself the answer); speaking over the track is poor UX, and on UTM piper would compete for `default` and fail with `aplay: Device or resource busy`. Idle, error, and non-playing Spotify states SHALL still produce a spoken confirmation as they do for BBC.

#### Scenario: now_playing while current provider is Spotify hits Spotify Web API

- **WHEN** `current_provider == Spotify`
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator calls `GET /v1/me/player/currently-playing`
- **AND** maps the response to `{ state, title, position_s, duration_s, source: "spotify" }`
- **AND** the envelope contains no `stream_url` field

#### Scenario: now_playing reports idle when Spotify is the provider but nothing is playing

- **WHEN** `current_provider == Spotify`
- **AND** Spotify's `/currently-playing` returns 204 (no content currently playing)
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the response is HTTP 200 with `result.state: "idle"`, `result.title: null`, `result.source: "spotify"`

#### Scenario: now_playing suppresses TTS when Spotify is actively playing

- **WHEN** `current_provider == Spotify`
- **AND** Spotify's `/currently-playing` returns a 200 with an item (state will be `playing`)
- **AND** a voice client triggers `now_playing` (e.g. "what's playing")
- **THEN** the response envelope contains `result.state: "playing"`, `result.title`, `result.source: "spotify"`
- **AND** the envelope does NOT contain a `result.tts` diagnostic field
- **AND** the orchestrator does NOT issue any piper / TTS request for this turn

#### Scenario: now_playing still speaks when Spotify is idle

- **WHEN** `current_provider == Spotify`
- **AND** Spotify's `/currently-playing` returns 204 or `item: null` (state will be `idle`)
- **AND** a voice client triggers `now_playing`
- **THEN** the envelope contains `result.state: "idle"`, `result.source: "spotify"`
- **AND** the orchestrator issues a piper / TTS request ("Nothing is playing.")
- **AND** the envelope's `result.tts` diagnostic is populated
