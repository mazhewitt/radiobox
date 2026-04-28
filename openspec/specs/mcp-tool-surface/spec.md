# mcp-tool-surface Specification

## Purpose
TBD - created by archiving change orchestrator-container-on-vm. Update Purpose after archive.
## Requirements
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

### Requirement: Tool schemas are discoverable and source-of-truth identical

The orchestrator SHALL serve `GET /mcp/tools` returning the canonical tool-schema array. The JSON returned SHALL be byte-identical (after deterministic field ordering) to the schemas shipped to the Gemma function-calling adapter in the voice bridge.

#### Scenario: GET /mcp/tools returns all six schemas

- **WHEN** an MCP client GETs `/mcp/tools`
- **THEN** the response is HTTP 200 with a JSON array of six tool-definition objects
- **AND** each object has the OpenAI-compat `{ "type": "function", "function": { "name": ..., "description": ..., "parameters": ... } }` shape
- **AND** the names are exactly `play_live_radio`, `play_podcast`, `play_programme`, `search_bbc_sounds`, `playback_control`, `now_playing`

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
- **AND** an MCP client POSTs to `/mcp/tools/play_programme` for a programme that requires Tier 3
- **THEN** the response is HTTP 503 with `{ "ok": false, "tool": "play_programme", "error": { "kind": "resolver_unreachable", ... } }`
- **AND** the orchestrator process remains running

#### Scenario: Unknown station name

- **WHEN** an MCP client POSTs `{ "station": "Station Xyzzy", "heard_text": "play xyzzy" }` to `/mcp/tools/play_live_radio`
- **THEN** the response is HTTP 404 with `{ "ok": false, "tool": "play_live_radio", "error": { "kind": "unknown_entity", "message": "..." } }`

### Requirement: Health endpoint reports dependency state without gating on it

The orchestrator SHALL expose `GET /health` returning HTTP 200 with a body that reports orchestrator process state and the reachability of each upstream dependency. The endpoint SHALL return 200 even when one or more upstreams are unreachable; readiness facts live in the body, not the status code.

The body shape SHALL include at minimum:

```json
{
  "orchestrator": { "running": true, "version": "<commit-or-build-id>", "started_at": "<iso8601>" },
  "ollama": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "reason"?: string },
  "resolver": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "reason"?: string }
}
```

#### Scenario: All dependencies reachable

- **WHEN** Ollama and resolver are both reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `ollama.reachable: true` and `resolver.reachable: true`

#### Scenario: Ollama unreachable, resolver reachable

- **WHEN** Ollama is unreachable but resolver is reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `ollama.reachable: false`, `ollama.reason` populated, and `resolver.reachable: true`
- **AND** the orchestrator's other endpoints continue to serve

#### Scenario: resolver unreachable, Ollama reachable

- **WHEN** resolver is unreachable but Ollama is reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `resolver.reachable: false`, `resolver.reason` populated, and `ollama.reachable: true`
- **AND** Tier 1 and Tier 2 live-radio paths still succeed when invoked (they do not require resolver)
- **AND** Tier 3 paths return `resolver_unreachable` when invoked

### Requirement: Voice bridge is exposed alongside the MCP surface

The orchestrator SHALL serve `POST /listen` (multipart WAV upload), `POST /say` (`{ "text": string }`), and `POST /voice/warmup` (no body) so the laptop CLI can drive the speech-understanding pipeline server-side. Successful responses SHALL include the resolved tool call, the resolved entity, and the playback result, mirroring the existing CLI output today.

#### Scenario: POST /listen runs the full pipeline

- **WHEN** an operator POSTs a WAV saying "play Radio 4" to `/listen`
- **AND** the configured playback target is `dry_run`
- **THEN** the orchestrator runs voice → tool-call → resolve → playback
- **AND** the response is HTTP 200 with `{ "ok": true, "tool": "play_live_radio", "result": { "heard_text": "...", "station_id": "bbc_radio_fourfm", "tier": "tier2", "stream_url": "...", "playback_target": "dry_run", "playback_status": "ok" }, "error": null }`

#### Scenario: POST /say accepts a text utterance

- **WHEN** an operator POSTs `{ "text": "play Radio 4" }` to `/say`
- **THEN** the orchestrator runs the same voice pipeline against the text path
- **AND** the response shape matches `/listen`'s

#### Scenario: POST /voice/warmup primes the model

- **WHEN** an operator POSTs `/voice/warmup`
- **AND** Ollama is reachable
- **THEN** the response is HTTP 200 with `{ "ok": true, "result": { "warmed": true, "duration_ms": <number> }, "error": null }`
- **AND** subsequent `/listen` and `/say` calls observe the documented warm-path latency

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

