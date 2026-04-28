## MODIFIED Requirements

### Requirement: Orchestrator exposes the six MCP tools over HTTP

The orchestrator SHALL serve a complete MCP tool surface over HTTP at the following paths. Each `POST` endpoint accepts a JSON body whose shape matches the corresponding tool-call argument schema, and returns a uniform envelope.

| Path | Method | Body |
|------|--------|------|
| `/mcp/tools/play_live_radio` | POST | `{ "station": string, "heard_text": string }` |
| `/mcp/tools/play_podcast` | POST | `{ "podcast": string, "heard_text": string }` |
| `/mcp/tools/play_programme` | POST | `{ "programme": string, "heard_text": string }` |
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

The `result` object for the `play_*` and `now_playing` tools SHALL NOT contain a `stream_url` field. Playback ownership has moved to the resolver; the orchestrator forwards resolver `/play`/`/state` responses into the envelope and never carries URLs.

#### Scenario: play_live_radio forwards to resolver /play and returns no stream_url

- **WHEN** an MCP client POSTs `{ "station": "Radio 4", "heard_text": "play radio four" }` to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator resolves the station to canonical ID `bbc_radio_fourfm`
- **AND** POSTs `{ "kind": "live_radio", "name": "bbc_radio_fourfm" }` to the resolver's `/play` endpoint
- **AND** returns `{ "ok": true, "tool": "play_live_radio", "result": { "station_id": "bbc_radio_fourfm", "tier": "tier2", "state": "playing", "title": "Radio 4", ... }, "error": null }` with HTTP 200
- **AND** no field at any nesting level of the envelope contains a stream URL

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

### Requirement: now_playing reports state from the resolver, not from a local target

In this slice, the orchestrator SHALL source `now_playing` data from the resolver's `GET /state` endpoint. The `result.source` field SHALL be one of `tier1`/`tier2`/`tier3` (or null if no playback is active), describing the *tier* the resolver used — never a stream URL. MCP clients and tests SHALL NOT assume a particular URL shape; the field's contract is enumerated values, not opaque strings.

#### Scenario: Test fixtures assert state and tier source, not URL

- **WHEN** the contract test suite asserts `now_playing` results
- **THEN** assertions check `result.state` is one of the enumerated values
- **AND** assertions check `result.source`, when present, is one of `tier1`/`tier2`/`tier3`
- **AND** no test asserts a URL prefix or a specific URL string

#### Scenario: now_playing reflects an idle resolver

- **WHEN** the resolver has no active mpv child (state `idle`)
- **AND** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the response is HTTP 200 with `result.state: "idle"`, `result.title: null`, `result.source: null`
