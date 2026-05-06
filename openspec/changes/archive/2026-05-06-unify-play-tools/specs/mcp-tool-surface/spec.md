## MODIFIED Requirements

### Requirement: Orchestrator exposes the six MCP tools over HTTP

The orchestrator SHALL serve a complete MCP tool surface over HTTP at the following paths. The on-demand intent collapses to a single tool, so the surface is now five tools rather than the previous six. Each `POST` endpoint accepts a JSON body whose shape matches the corresponding tool-call argument schema, and returns a uniform envelope.

| Path | Method | Body |
|------|--------|------|
| `/mcp/tools/play_live_radio` | POST | `{ "station": string, "heard_text": string }` |
| `/mcp/tools/play_audio` | POST | `{ "name": string, "heard_text": string }` |
| `/mcp/tools/search_bbc_sounds` | POST | `{ "query": string, "heard_text": string }` |
| `/mcp/tools/playback_control` | POST | `{ "action": "pause"\|"resume"\|"stop", "heard_text": string }` |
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

The `result` object for the `play_*` and `now_playing` tools SHALL NOT contain a `stream_url` field. Playback ownership lives in the resolver; the orchestrator forwards resolver `/play`/`/state` responses into the envelope and never carries URLs.

#### Scenario: play_live_radio forwards to resolver /play and returns no stream_url

- **WHEN** an MCP client POSTs `{ "station": "Radio 4", "heard_text": "play radio four" }` to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator resolves the station to canonical ID `bbc_radio_fourfm`
- **AND** POSTs `{ "kind": "live_radio", "name": "bbc_radio_fourfm" }` to the resolver's `/play` endpoint
- **AND** returns `{ "ok": true, "tool": "play_live_radio", "result": { "station_id": "bbc_radio_fourfm", "tier": "tier2", "state": "playing", "title": "Radio 4", ... }, "error": null }` with HTTP 200
- **AND** no field at any nesting level of the envelope contains a stream URL

#### Scenario: play_audio forwards to resolver and returns no stream_url

- **WHEN** an MCP client POSTs `{ "name": "in our time", "heard_text": "play in our time" }` to `/mcp/tools/play_audio`
- **THEN** the orchestrator POSTs `{ "kind": "audio", "name": "in our time" }` to the resolver's `/play` endpoint (or the equivalent unified resolve+play flow)
- **AND** returns `{ "ok": true, "tool": "play_audio", "result": { "programme_id": "b006qykl", "tier": "tier1"|"tier3", "state": "playing", "title": ..., ... }, "error": null }` with HTTP 200
- **AND** no field at any nesting level of the envelope contains a stream URL

#### Scenario: play_audio for a non-curated brand still resolves via Tier 3

- **WHEN** an MCP client POSTs `{ "name": "the kitchen cabinet", "heard_text": "play the kitchen cabinet" }` to `/mcp/tools/play_audio`
- **AND** "the kitchen cabinet" is not in the curated catalog
- **THEN** the orchestrator delegates to the resolver, which runs the merged Tier 1 + Tier 3 path
- **AND** the response envelope has `ok: true` with `tool: "play_audio"` and a non-null `result.programme_id`
- **AND** the response is NOT HTTP 404 `unknown_entity` solely because the name is missing from the curated catalog

#### Scenario: search_bbc_sounds returns a result list without playback

- **WHEN** an MCP client POSTs `{ "query": "in our time", "heard_text": "search for in our time" }` to `/mcp/tools/search_bbc_sounds`
- **THEN** the orchestrator delegates to resolver's `/search` endpoint
- **AND** returns `{ "ok": true, "tool": "search_bbc_sounds", "result": { "results": [ ... ] }, "error": null }` with HTTP 200
- **AND** does not start playback

#### Scenario: playback_control pauses an in-flight stream

- **WHEN** the resolver is currently playing
- **AND** an MCP client POSTs `{ "action": "pause", "heard_text": "pause" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator delegates to resolver's `/pause` endpoint
- **AND** returns `{ "ok": true, "tool": "playback_control", "result": { "state": "paused", ... }, "error": null }` with HTTP 200

#### Scenario: now_playing returns canonical state from resolver /state

- **WHEN** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator GETs the resolver's `/state` endpoint
- **AND** returns the resolver's body wrapped in the standard MCP envelope
- **AND** the response shape includes `state` (`playing|paused|stopped|loading|error|idle`), `title`, and where applicable `position_s`, `duration_s`, and `source` (`tier1`|`tier2`|`tier3`)
- **AND** the response does not contain a `stream_url` field

#### Scenario: Validation failure returns HTTP 400 with a typed error

- **WHEN** an MCP client POSTs an empty body or a body with the wrong shape (e.g. missing `heard_text`) to `/mcp/tools/play_live_radio`
- **THEN** the response is HTTP 400 with `{ "ok": false, "tool": "play_live_radio", "result": null, "error": { "kind": "validation", "message": "..." } }`

### Requirement: Tool schemas are discoverable and source-of-truth identical

The orchestrator SHALL serve `GET /mcp/tools` returning the canonical tool-schema array. The JSON returned SHALL be byte-identical (after deterministic field ordering) to the schemas shipped to the Gemma function-calling adapter in the voice bridge.

#### Scenario: GET /mcp/tools returns all five schemas

- **WHEN** an MCP client GETs `/mcp/tools`
- **THEN** the response is HTTP 200 with a JSON array of five tool-definition objects
- **AND** each object has the OpenAI-compat `{ "type": "function", "function": { "name": ..., "description": ..., "parameters": ... } }` shape
- **AND** the names are exactly `play_live_radio`, `play_audio`, `search_bbc_sounds`, `playback_control`, `now_playing`

#### Scenario: Schemas served match the schemas shipped to Gemma

- **WHEN** the test suite calls `GET /mcp/tools` against a running orchestrator
- **AND** independently calls the in-process voice-bridge code path that serialises tool definitions for Ollama
- **THEN** the two JSON arrays compare equal (after deterministic field ordering)

### Requirement: Upstream failures return typed errors, not crashes

When an upstream dependency (Ollama, resolver, the resolver pipeline, the playback target) fails, the orchestrator SHALL return a typed error in the standard envelope and SHALL NOT crash the process. HTTP status SHALL follow the error kind:

| Error kind | HTTP status |
|------------|-------------|
| `validation` | 400 |
| `unknown_entity` | 404 |
| `resolver_unreachable` | 503 |
| `ollama_unreachable` | 503 |
| `resolve_failed` | 502 |
| `playback_failed` | 502 |
| `internal` | 500 |

#### Scenario: Ollama is unreachable when /listen is called

- **WHEN** Ollama is not reachable at `${OLLAMA_BASE_URL}`
- **AND** an MCP client POSTs a WAV to `/listen`
- **THEN** the response is HTTP 503 with `{ "ok": false, "tool": null, "error": { "kind": "ollama_unreachable", "message": "..." } }`
- **AND** the orchestrator process remains running and responsive on other endpoints

#### Scenario: resolver is unreachable when a Tier 3 path is needed

- **WHEN** resolver is not reachable at `${RESOLVER_URL}` (e.g. its container was stopped)
- **AND** an MCP client POSTs to `/mcp/tools/play_audio` for a name that requires Tier 3
- **THEN** the response is HTTP 503 with `{ "ok": false, "tool": "play_audio", "error": { "kind": "resolver_unreachable", ... } }`
- **AND** the orchestrator process remains running

#### Scenario: Unknown station name

- **WHEN** an MCP client POSTs `{ "station": "Station Xyzzy", "heard_text": "play xyzzy" }` to `/mcp/tools/play_live_radio`
- **THEN** the response is HTTP 404 with `{ "ok": false, "tool": "play_live_radio", "error": { "kind": "unknown_entity", "message": "..." } }`

#### Scenario: Unknown audio name (no candidate scores above MIN_PLAUSIBLE)

- **WHEN** an MCP client POSTs `{ "name": "totally fictional show", "heard_text": "..." }` to `/mcp/tools/play_audio`
- **AND** the merged Tier 1 + Tier 3 candidate set yields no candidate above `MIN_PLAUSIBLE`
- **THEN** the response is HTTP 404 with `{ "ok": false, "tool": "play_audio", "error": { "kind": "unknown_entity", ... } }`

### Requirement: Direct MCP tools do not speak by default

The orchestrator SHALL keep `/mcp/tools/*` endpoints free of TTS side effects by default. Spoken responses are attached to voice bridge endpoints (`/listen`, `/say`) so MCP clients can call tools without causing unexpected audible output.

#### Scenario: MCP play_audio call remains JSON-only

- **WHEN** an MCP client POSTs `{ "name": "in our time", "heard_text": "play in our time" }` to `/mcp/tools/play_audio`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator delegates to the resolver
- **AND** it returns the standard JSON envelope
- **AND** it does not call the TTS service

