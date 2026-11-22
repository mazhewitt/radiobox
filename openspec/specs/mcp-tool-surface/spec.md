## Purpose

The MCP orchestrator surface exposes six tools (play control, search, and state query) via HTTP endpoints, enabling programmatic voice dispatch and tool observation.

## Requirements

### Requirement: Tool schemas are discoverable and source-of-truth identical

The orchestrator SHALL serve `GET /mcp/tools` returning the tool-schema array for exactly the tools it can run. For every tool listed, the JSON returned SHALL be byte-identical (after deterministic field ordering) to the schema shipped to the Gemma function-calling adapter in the voice bridge; the endpoint filters the shared schemas and never restates them. The listed set MAY be a proper subset of the voice bridge's tool union.

#### Scenario: GET /mcp/tools returns exactly the handled schemas

- **WHEN** an MCP client GETs `/mcp/tools`
- **THEN** the response is HTTP 200 with a JSON array of seven tool-definition objects
- **AND** each object has the OpenAI-compat `{ "type": "function", "function": { "name": ..., "description": ..., "parameters": ... } }` shape
- **AND** the names are exactly `play_live_radio`, `play_audio`, `list_episodes`, `playback_control`, `now_playing`, `add_to_shopping_list`, `play_spotify`
- **AND** that set is exactly the set of tools with an MCP handler (`POST /mcp/tools/<name>`, or `GET /mcp/tools/now_playing`); tools the voice bridge dispatches but the orchestrator cannot run over HTTP are not listed

#### Scenario: Schemas served match the schemas shipped to Gemma

- **WHEN** the test suite calls `GET /mcp/tools` against a running orchestrator
- **AND** independently calls the in-process voice-bridge code path that serialises tool definitions for Ollama
- **THEN** the served array compares equal (after deterministic field ordering) to that code path's array filtered to the tools with an MCP handler
- **AND** the test fails if any served schema differs from the shared module's definition of the same tool

#### Scenario: play_audio schema declares name, heard_text and an optional episode

- **WHEN** the canonical tool-schema array contains the `play_audio` entry
- **THEN** its `function.parameters` declares `name: string` (required), `heard_text: string` (required) and `episode: string` (optional)
- **AND** the `episode` description states the verbatim-token rule (stripped of "the" / "episode" / "one"), that a topic phrase ("about card shuffles") is passed through as the selector, and that it is left unset for a plain programme request

#### Scenario: list_episodes schema declares name and heard_text

- **WHEN** the canonical tool-schema array contains the `list_episodes` entry
- **THEN** its `function.parameters` declares `name: string` (required) and `heard_text: string` (required) and nothing else
- **AND** its description says it is for "what episodes are there" / "what haven't I heard" questions about a named programme, never for playing

#### Scenario: play_spotify schema declares query and heard_text

- **WHEN** the canonical tool-schema array contains the `play_spotify` entry
- **THEN** its `function.parameters` declares `heard_text: string` (required) and the optional string fields `track`, `album`, `artist`, `playlist`, `show`, `episode`, `genre`, `year` and `query`
- **AND** `heard_text` is the only required parameter, and `query` is described as a freeform fallback for when no structured field applies
- **AND** it does NOT declare a `context_uri`, `device_id`, or other Spotify-internal parameter (those are computed server-side)

### Requirement: Upstream failures return typed errors, not crashes

When an upstream dependency (Ollama, resolver, the resolver pipeline, the playback target, the WhatsApp bridge, or the Spotify Web API) fails, the orchestrator SHALL return a typed error in the standard envelope and SHALL NOT crash the process. HTTP status SHALL follow the error kind:

| Error kind | HTTP status |
|------------|-------------|
| `validation` | 400 |
| `unknown_entity` | 404 |
| `resolver_unreachable` | 503 |
| `ollama_unreachable` | 503 |
| `whatsapp_unreachable` | 503 |
| `spotify_unauthorised` | 503 |
| `spotify_unreachable` | 503 |
| `resolve_failed` | 502 |
| `playback_failed` | 502 |
| `whatsapp_send_failed` | 502 |
| `spotify_play_failed` | 502 |
| `internal` | 500 |

#### Scenario: Ollama is unreachable when /listen is called

- **WHEN** Ollama is not reachable at `${OLLAMA_BASE_URL}`
- **AND** an MCP client POSTs a WAV to `/listen`
- **THEN** the response is HTTP 503 with `{ "ok": false, ..., "error": { "kind": "ollama_unreachable", "message": "..." } }`
- **AND** the process does NOT crash

#### Scenario: Spotify Web API is unreachable

- **WHEN** the Spotify Web API base URL is not reachable
- **AND** an MCP client POSTs a valid `play_spotify` request
- **THEN** the response is HTTP 503 with `{ "ok": false, "tool": "play_spotify", "result": null, "error": { "kind": "spotify_unreachable", "message": "..." } }`
- **AND** the orchestrator does NOT crash

#### Scenario: Spotify play call fails with a non-401 5xx

- **WHEN** the Spotify Web API responds 5xx to `PUT /v1/me/player/play`
- **THEN** the response is HTTP 502 with `{ "ok": false, "tool": "play_spotify", "result": null, "error": { "kind": "spotify_play_failed", "message": "..." } }`

### Requirement: now_playing reports state from the resolver, not from a local target

In this slice, the orchestrator SHALL source `now_playing` data from the resolver's `GET /state` endpoint **when `current_provider == Bbc`**, and from the Spotify Web API's `GET /v1/me/player/currently-playing` **when `current_provider == Spotify`**. The `result.source` field SHALL be one of `tier1`/`tier2`/`tier3`/`spotify` (or null if no playback is active), describing the source the orchestrator used — never a stream URL. MCP clients and tests SHALL NOT assume a particular URL shape; the field's contract is enumerated values, not opaque strings.

#### Scenario: Test fixtures assert state and source, not URL

- **WHEN** the contract test suite asserts `now_playing` results
- **THEN** assertions check `result.state` is one of the enumerated values
- **AND** assertions check `result.source`, when present, is one of `tier1`/`tier2`/`tier3`/`spotify`
- **AND** no test asserts a URL prefix or a specific URL string

#### Scenario: now_playing reflects an idle resolver when provider is BBC

- **WHEN** `current_provider == Bbc`
- **AND** the resolver has no active mpv child (state `idle`)
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the response is HTTP 200 with `result.state: "idle"`, `result.title: null`, `result.source: null`

#### Scenario: now_playing reports Spotify source when provider is Spotify

- **WHEN** `current_provider == Spotify`
- **AND** Spotify is currently playing the album "Abbey Road"
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the response is HTTP 200 with `result.state: "playing"`, `result.title` derived from the Spotify response, `result.source: "spotify"`
- **AND** the response has no `stream_url` field

### Requirement: There is no BBC catalogue-search tool; find and search requests for BBC content dispatch `play_audio`

The orchestrator SHALL NOT expose a BBC catalogue-search tool, over MCP HTTP or in any LLM tool list or system prompt. A request to find or search for a BBC programme SHALL be dispatched as `play_audio` with the programme title the user said, so it reaches the on-demand ranker and its play / ask / refuse verdict. Prompt guidance for this routing SHALL NOT quote a verbatim example utterance.

#### Scenario: The retired search endpoint answers as an unknown tool

- **WHEN** an MCP client POSTs any body to `/mcp/tools/search_bbc_sounds`
- **THEN** the response is identical in status and error kind to a POST naming any other unknown tool
- **AND** the orchestrator issues no request to the resolver

#### Scenario: A model that still emits the retired tool takes the unknown-tool path

- **WHEN** the LLM returns a `search_bbc_sounds` tool call
- **THEN** tool-call parsing fails with the ordinary unknown-tool error
- **AND** nothing is played

#### Scenario: BBC prompts route find and search requests to play_audio

- **WHEN** the BBC scoped prompt and the aggregator prompt are assembled
- **THEN** neither names `search_bbc_sounds`, and neither tool list contains it
- **AND** both state that a request to find or search for a programme is `play_audio`

### Requirement: Orchestrator exposes its MCP tools over HTTP

The orchestrator SHALL serve a complete MCP tool surface over HTTP at the following paths. The on-demand intent collapses to a single tool, so the surface is six POST/GET tool endpoints (the four remaining originals plus `play_spotify` and, from `bbc-episode-topic-and-list`, `list_episodes`). Each `POST` endpoint accepts a JSON body whose shape matches the corresponding tool-call argument schema, and returns a uniform envelope.

| Path | Method | Body |
|------|--------|------|
| `/mcp/tools/play_live_radio` | POST | `{ "station": string, "heard_text": string }` |
| `/mcp/tools/play_audio` | POST | `{ "name": string, "heard_text": string }` |
| `/mcp/tools/list_episodes` | POST | `{ "name": string, "heard_text": string }` |
| `/mcp/tools/play_spotify` | POST | `{ "heard_text": string, "query"?: string, "track"?: string, "album"?: string, "artist"?: string, "playlist"?: string, "show"?: string, "episode"?: string, "genre"?: string, "year"?: string }` (only `heard_text` is required) |
| `/mcp/tools/playback_control` | POST | `{ "action": "pause"\|"resume"\|"stop"\|"next"\|"previous"\|"restart"\|"volume_up"\|"volume_down", "heard_text": string }` |
| `/mcp/tools/now_playing` | GET | (none) |

The response envelope SHALL be:

```json
{ "ok": true,  "tool": "<name>", "result": { ... }, "error": null }
```

…on success, or:

```json
{ "ok": false, "tool": "<name>", "result": null, "error": { "kind": string, "message": string } }
```

…on failure.

The `result` object for the BBC `play_*` and `now_playing` tools SHALL NOT contain a `stream_url` field. Playback ownership for BBC content lives in the resolver; the orchestrator forwards resolver `/play`/`/state` responses into the envelope and never carries URLs. The `play_spotify` tool SHALL NOT return a `stream_url` either — Spotify playback is initiated by an opaque Spotify Web API call against the librespot device; no URL is ever surfaced.

For `playback_control`, the `result` shape varies by action:

- `pause`/`resume`/`stop`: `{ "state": "paused"|"playing"|"stopped", ... }` from the underlying provider.
- `next`/`previous`: `{ "action": "next"|"previous", "provider": "spotify"|"bbc", ["status": "not_supported_for_provider"] }`. The `status` field is present only when the provider does not support the action.
- `restart`: `{ "action": "restart", ["provider": "spotify"|"bbc"], ["kind": "track"|"on_demand"|"live"], ["rewound_s": integer, "programme_title": string, "status": "rewind_out_of_buffer"|"schedule_unavailable"|"nothing_playing"] }`. For Spotify and BBC on-demand success, no `status` field; `provider` and `kind` present. For BBC live success, `kind == "live"` and `rewound_s` + `programme_title` are present. For refusals, `status` describes the cause; `nothing_playing` MAY omit `provider`/`kind` because the orchestrator returns it before identifying the active provider (e.g. resolver state unreachable).
- `volume_up`/`volume_down`: `{ "action": "volume_up"|"volume_down", "provider": "spotify"|"bbc", "volume_percent": integer, "clamped": boolean }`.

#### Scenario: play_live_radio forwards to resolver /play and returns no stream_url

- **WHEN** an MCP client POSTs `{ "station": "Radio 4", "heard_text": "play radio four" }` to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator POSTs `{ "kind": "live_radio", "name": "Radio 4" }` to the resolver's `/play` endpoint, forwarding the station name as given (the resolver resolves it to the canonical station, here `bbc_radio_fourfm`)
- **AND** returns `{ "ok": true, "tool": "play_live_radio", "result": { "station_id": "Radio 4", "tier": ..., "source": "tier2", "state": "playing", "title": "Radio 4", "heard_text": "play radio four", ... }, "error": null }` with HTTP 200, where `station_id` echoes the requested station name
- **AND** no field at any nesting level of the envelope contains a stream URL

#### Scenario: play_audio forwards to resolver and returns no stream_url

- **WHEN** an MCP client POSTs `{ "name": "in our time", "heard_text": "play in our time" }` to `/mcp/tools/play_audio`
- **THEN** the orchestrator POSTs `{ "kind": "audio", "name": "in our time" }` to the resolver's `/play` endpoint (or the equivalent unified resolve+play flow)
- **AND** returns `{ "ok": true, "tool": "play_audio", "result": { "programme": "in our time", "tier": ..., "source": "tier1"|"tier3", "state": "playing", "title": ..., ... }, "error": null }` with HTTP 200
- **AND** when on-demand ranking is enabled, `result.chosen_programme_id` carries the played programme's PID (e.g. `b006qykl`)
- **AND** no field at any nesting level of the envelope contains a stream URL

#### Scenario: play_audio for a non-curated brand still resolves via Tier 3

- **WHEN** an MCP client POSTs `{ "name": "the kitchen cabinet", "heard_text": "play the kitchen cabinet" }` to `/mcp/tools/play_audio`
- **AND** "the kitchen cabinet" is not in the curated catalog
- **THEN** the orchestrator delegates to the resolver, which runs the merged Tier 1 + Tier 3 path
- **AND** the response envelope has `ok: true` with `tool: "play_audio"`, and when on-demand ranking is enabled a non-null `result.chosen_programme_id`
- **AND** the response is NOT HTTP 404 `unknown_entity` solely because the name is missing from the curated catalog

#### Scenario: play_spotify searches and plays an album or playlist

- **WHEN** an MCP client POSTs `{ "query": "the Beatles", "heard_text": "play the Beatles on Spotify" }` to `/mcp/tools/play_spotify`
- **THEN** the orchestrator calls `GET /v1/search?type=artist,album,playlist&limit=5&q=the%20Beatles` against the Spotify Web API (the no-structured-fields freeform search)
- **AND** picks via the fallback heuristic specified in `spotify-playback` (artist exact-match → artist sound-alike → Spotify-owned playlist → top album → fallback playlist), here the exact artist match "The Beatles"
- **AND** looks up the librespot device by `name == "Radiobox"` via `GET /v1/me/player/devices`
- **AND** issues `PUT /v1/me/player/play` with the chosen `context_uri` and the resolved `device_id`
- **AND** returns `{ "ok": true, "tool": "play_spotify", "result": { "context_type": "artist"|"album"|"playlist", "context_uri": "spotify:...", "context_name": "<artist, album or playlist name>", "device_name": "Radiobox", "state": "playing", "heard_text": "play the Beatles on Spotify" }, "error": null }` with HTTP 200
- **AND** no field at any nesting level of the envelope contains a stream URL

#### Scenario: play_spotify with empty or whitespace-only query

- **WHEN** an MCP client POSTs `{ "query": "", "heard_text": "..." }` (or a query of whitespace only) to `/mcp/tools/play_spotify`
- **THEN** the response is HTTP 400 with `{ "ok": false, "tool": "play_spotify", "result": null, "error": { "kind": "validation", "message": "..." } }`
- **AND** no Spotify Web API call is issued

#### Scenario: play_spotify when Spotify is unauthorised returns a typed error

- **WHEN** the Spotify Web API client is in the unauthorised degraded state (refresh token missing or invalid)
- **AND** an MCP client POSTs a valid request to `/mcp/tools/play_spotify`
- **THEN** the response is HTTP 503 with `{ "ok": false, "tool": "play_spotify", "result": null, "error": { "kind": "spotify_unauthorised", "message": "..." } }`

#### Scenario: playback_control pauses an in-flight stream

- **WHEN** the resolver is currently playing
- **AND** an MCP client POSTs `{ "action": "pause", "heard_text": "pause" }` to `/mcp/tools/playback_control`
- **AND** `current_provider == Bbc`
- **THEN** the orchestrator delegates to resolver's `/pause` endpoint
- **AND** returns `{ "ok": true, "tool": "playback_control", "result": { "state": "paused", ... }, "error": null }` with HTTP 200

#### Scenario: playback_control accepts the next action

- **WHEN** an MCP client POSTs `{ "action": "next", "heard_text": "next" }` to `/mcp/tools/playback_control`
- **THEN** the response is HTTP 200 (or HTTP 5xx on provider error) — NOT HTTP 400 `validation`
- **AND** the response envelope's `tool` field is `"playback_control"`

#### Scenario: playback_control accepts the restart action

- **WHEN** an MCP client POSTs `{ "action": "restart", "heard_text": "restart the track" }` to `/mcp/tools/playback_control`
- **THEN** the response is HTTP 200
- **AND** the response envelope's `tool` field is `"playback_control"`
- **AND** the response envelope's `result.action == "restart"`

#### Scenario: playback_control accepts the volume_up action

- **WHEN** an MCP client POSTs `{ "action": "volume_up", "heard_text": "louder" }` to `/mcp/tools/playback_control`
- **THEN** the response is HTTP 200 (or HTTP 5xx on provider error)
- **AND** the response envelope's `result.action == "volume_up"`

#### Scenario: now_playing returns canonical state from resolver /state when provider is BBC

- **WHEN** `current_provider == Bbc`
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator GETs the resolver's `/state` endpoint
- **AND** returns the resolver's body wrapped in the standard MCP envelope
- **AND** the response shape includes `state` (`playing|paused|stopped|loading|error|idle`), `title`, and where applicable `position_s`, `duration_s`, and `source` (`tier1`|`tier2`|`tier3`|`spotify`)
- **AND** the response does not contain a `stream_url` field

#### Scenario: Validation failure returns HTTP 400 with a typed error

- **WHEN** an MCP client POSTs an empty body or a body with the wrong shape (e.g. missing `heard_text`) to `/mcp/tools/play_live_radio`
- **THEN** the response is HTTP 400 with `{ "ok": false, "tool": "play_live_radio", "result": null, "error": { "kind": "validation", "message": "..." } }`
