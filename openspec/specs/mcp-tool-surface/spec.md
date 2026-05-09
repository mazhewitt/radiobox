# mcp-tool-surface Specification

## Purpose
TBD - created by archiving change orchestrator-container-on-vm. Update Purpose after archive.
## Requirements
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

When an upstream dependency (Ollama, resolver, the resolver pipeline, the playback target, or the WhatsApp bridge) fails, the orchestrator SHALL return a typed error in the standard envelope and SHALL NOT crash the process. HTTP status SHALL follow the error kind:

| Error kind | HTTP status |
|------------|-------------|
| `validation` | 400 |
| `unknown_entity` | 404 |
| `resolver_unreachable` | 503 |
| `ollama_unreachable` | 503 |
| `whatsapp_unreachable` | 503 |
| `resolve_failed` | 502 |
| `playback_failed` | 502 |
| `whatsapp_send_failed` | 502 |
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

#### Scenario: WhatsApp bridge is unreachable

- **WHEN** the WhatsApp bridge container is not running OR is unreachable on its configured address
- **AND** an MCP client POSTs to `/mcp/tools/add_to_shopping_list`
- **THEN** the response is HTTP 503 with `{ "ok": false, "tool": "add_to_shopping_list", "error": { "kind": "whatsapp_unreachable", "message": "..." } }`
- **AND** the orchestrator process remains running and responsive on other endpoints

#### Scenario: WhatsApp bridge accepts the request but the send fails

- **WHEN** the WhatsApp bridge returns a non-success response (e.g. authentication expired, group not found, network error to WhatsApp servers)
- **AND** an MCP client POSTs to `/mcp/tools/add_to_shopping_list`
- **THEN** the response is HTTP 502 with `{ "ok": false, "tool": "add_to_shopping_list", "error": { "kind": "whatsapp_send_failed", "message": "..." } }`
- **AND** the orchestrator does NOT retry the send

#### Scenario: Unknown station name

- **WHEN** an MCP client POSTs `{ "station": "Station Xyzzy", "heard_text": "play xyzzy" }` to `/mcp/tools/play_live_radio`
- **THEN** the response is HTTP 404 with `{ "ok": false, "tool": "play_live_radio", "error": { "kind": "unknown_entity", "message": "..." } }`

#### Scenario: Unknown audio name (no candidate scores above MIN_PLAUSIBLE)

- **WHEN** an MCP client POSTs `{ "name": "totally fictional show", "heard_text": "..." }` to `/mcp/tools/play_audio`
- **AND** the merged Tier 1 + Tier 3 candidate set yields no candidate above `MIN_PLAUSIBLE`
- **THEN** the response is HTTP 404 with `{ "ok": false, "tool": "play_audio", "error": { "kind": "unknown_entity", ... } }`

### Requirement: Health endpoint reports dependency state without gating on it

The orchestrator SHALL expose `GET /health` returning HTTP 200 with a body that reports orchestrator process state and the reachability of each upstream dependency, including the WhatsApp bridge. The endpoint SHALL return 200 even when one or more upstreams are unreachable; readiness facts live in the body, not the status code.

The body shape SHALL include at minimum:

```json
{
  "orchestrator": { "running": true, "version": "<commit-or-build-id>", "started_at": "<iso8601>" },
  "ollama": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "reason"?: string },
  "resolver": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "reason"?: string },
  "tts": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "enabled": bool, "reason"?: string },
  "whatsapp": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "group_jid": "...", "reason"?: string }
}
```

#### Scenario: All dependencies reachable

- **WHEN** Ollama, resolver, TTS, and the WhatsApp bridge are reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `ollama.reachable: true`, `resolver.reachable: true`, `tts.reachable: true`, and `whatsapp.reachable: true`

#### Scenario: Ollama unreachable, others reachable

- **WHEN** Ollama is unreachable but resolver, TTS, and WhatsApp are reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `ollama.reachable: false`, `ollama.reason` populated, and the other three reporting reachable
- **AND** the orchestrator's other endpoints continue to serve

#### Scenario: WhatsApp bridge unreachable does not fail health

- **WHEN** the WhatsApp bridge is unreachable but other dependencies are healthy
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `whatsapp.reachable: false` and `whatsapp.reason` populated
- **AND** non-WhatsApp tool calls remain usable

#### Scenario: Misconfigured group JID surfaces on first call, not via /health

- **WHEN** the bridge is reachable but `RADIOBOX_SHOPPING_LIST_GROUP_JID` is set to a JID that does not resolve to a group
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `whatsapp.reachable: true` (no `group_resolved` field is reported — the bridge's HTTP API does not expose group enumeration)
- **AND** the misconfig is surfaced on the next `add_to_shopping_list` call as `whatsapp_send_failed` with the bridge's error text in the response envelope and spoken via TTS

### Requirement: Voice bridge is exposed alongside the MCP surface

The orchestrator SHALL serve `POST /listen` (multipart audio upload), `POST /say` (`{ "text": string }`), and `POST /voice/warmup` (no body) so the laptop CLI and the on-device wakeword service can drive the speech-understanding pipeline server-side. `/listen` SHALL accept an optional `source` form field (`cli` default, `wakeword` for on-device captures) and optional capture-metadata fields (`capture_ms`, `wake_confidence`, `wake_model`); these are diagnostic and SHALL NOT alter pipeline semantics. Successful `/listen` and `/say` responses SHALL include the resolved tool call, the resolved entity, and the playback/control/search result. When `RADIOBOX_TTS_ENABLED=true`, `/listen` and `/say` SHALL also attempt spoken confirmations or error messages through the local TTS service and include a `tts` diagnostic object when speech was attempted.

#### Scenario: POST /listen runs the full pipeline with spoken confirmation enabled

- **WHEN** an operator POSTs a WAV saying "play Radio 4" to `/listen`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** resolver, Ollama, and TTS are reachable from the orchestrator
- **THEN** the orchestrator runs voice → tool-call → optional spoken confirmation → resolver playback
- **AND** the response is HTTP 200 with `{ "ok": true, "tool": "play_live_radio", "result": { "heard_text": "...", "station_id": "bbc_radio_fourfm", "tier": "tier2", "state": "playing", "tts": { ... } }, "error": null }`
- **AND** the response does not contain a `stream_url`

#### Scenario: POST /listen accepts wakeword-source uploads

- **WHEN** the wakeword service POSTs a multipart upload to `/listen` with the WAV plus form fields `source=wakeword`, `capture_ms=4000`, `wake_confidence=0.83`, `wake_model=hey_jarvis`
- **AND** the orchestrator, Ollama, and resolver are reachable
- **THEN** the orchestrator runs the same pipeline it runs for `source=cli`
- **AND** the response envelope is the same shape as a CLI-driven `/listen`
- **AND** the orchestrator log includes `source=wakeword` and the capture-metadata fields for diagnostics

#### Scenario: POST /listen with unknown source is treated as cli

- **WHEN** an operator POSTs a WAV to `/listen` without a `source` field
- **THEN** the orchestrator processes the upload as `source=cli`
- **AND** the response envelope is unchanged from the pre-wakeword behaviour

#### Scenario: POST /say accepts a text utterance

- **WHEN** an operator POSTs `{ "text": "play Radio 4" }` to `/say`
- **THEN** the orchestrator runs the same voice pipeline against the text path
- **AND** the response shape matches `/listen`'s
- **AND** any TTS diagnostic is nested in `result.tts`

#### Scenario: POST /say error can be spoken without changing the primary error

- **WHEN** an operator POSTs `{ "text": "play Station Xyzzy" }` to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the response is the existing HTTP 404 `unknown_entity` envelope
- **AND** the orchestrator attempts to speak a concise error message through TTS
- **AND** TTS failure, if any, is reported as a diagnostic and does not replace the `unknown_entity` error

#### Scenario: POST /voice/warmup primes the model

- **WHEN** an operator POSTs `/voice/warmup`
- **AND** Ollama is reachable
- **THEN** the response is HTTP 200 with `{ "ok": true, "result": { "warmed": true, "duration_ms": <number> }, "error": null }`
- **AND** subsequent `/listen` and `/say` calls observe the documented warm-path latency
- **AND** warmup does not speak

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

### Requirement: Direct MCP tools do not speak by default

The orchestrator SHALL keep `/mcp/tools/*` endpoints free of TTS side effects by default. Spoken responses are attached to voice bridge endpoints (`/listen`, `/say`) so MCP clients can call tools without causing unexpected audible output.

#### Scenario: MCP play_audio call remains JSON-only

- **WHEN** an MCP client POSTs `{ "name": "in our time", "heard_text": "play in our time" }` to `/mcp/tools/play_audio`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator delegates to the resolver
- **AND** it returns the standard JSON envelope
- **AND** it does not call the TTS service

### Requirement: Orchestrator exposes the add_to_shopping_list MCP tool

The orchestrator SHALL serve the `add_to_shopping_list` tool over HTTP at `POST /mcp/tools/add_to_shopping_list`, accepting a JSON body of shape `{ "item": string, "heard_text": string }` and returning the standard MCP envelope. This tool wraps the WhatsApp bridge's `send_message` capability with a baked-in group JID; the bridge's other tools (e.g. `send_message`, `list_chats`, `download_media`) SHALL NOT be surfaced as orchestrator MCP tools.

#### Scenario: Successful add returns the standard envelope

- **WHEN** an MCP client POSTs `{ "item": "spaghetti", "heard_text": "add spaghetti to the shopping list" }` to `/mcp/tools/add_to_shopping_list`
- **AND** the WhatsApp bridge is reachable and the configured group JID resolves
- **THEN** the orchestrator normalizes the item and POSTs a send-message request to the bridge with the per-host group JID
- **AND** returns `{ "ok": true, "tool": "add_to_shopping_list", "result": { "item": "spaghetti", "group_jid": "...", "wa_message_id": "...", "tier": "wa_send" }, "error": null }` with HTTP 200
- **AND** the response does NOT contain the bridge's raw response shape verbatim — only the documented envelope fields

#### Scenario: GET /mcp/tools includes the new tool's schema

- **WHEN** an MCP client GETs `/mcp/tools`
- **THEN** the response array contains a tool-definition object for `add_to_shopping_list`
- **AND** the schema declares `item: string` (required) and `heard_text: string` (required) parameters
- **AND** the schema does NOT declare a `group_jid` parameter (the JID is not LLM-controllable; it is host config)

#### Scenario: Validation failure for empty item

- **WHEN** an MCP client POSTs `{ "item": "", "heard_text": "..." }` or omits `item`
- **THEN** the response is HTTP 400 with `{ "ok": false, "tool": "add_to_shopping_list", "result": null, "error": { "kind": "validation", "message": "..." } }`
- **AND** no request is forwarded to the WhatsApp bridge

#### Scenario: Direct MCP tool call does not speak

- **WHEN** an MCP client POSTs a valid request to `/mcp/tools/add_to_shopping_list`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the WhatsApp send is performed
- **AND** the standard JSON envelope is returned
- **AND** the TTS service is NOT invoked

### Requirement: WhatsApp bridge tools are wrapped, not surfaced

The orchestrator SHALL NOT register the WhatsApp bridge's MCP tools (`send_message`, `list_chats`, `search_contacts`, `download_media`, etc.) on its own MCP surface, even though those tools exist on the bridge. The orchestrator instead wraps a strict subset of bridge capabilities behind purpose-bound tools (initially: `add_to_shopping_list`). This pattern keeps the LLM's tool surface minimal and prevents the LLM from issuing unintended WhatsApp operations (e.g. messaging arbitrary contacts).

#### Scenario: GET /mcp/tools does not expose bridge tools

- **WHEN** an MCP client GETs `/mcp/tools`
- **THEN** the response array does NOT contain `send_message`, `list_chats`, `search_contacts`, `download_media`, `get_chat`, `get_contact`, `get_message_context`, `get_last_interaction`, `get_contact_chats`, `get_direct_chat_by_contact`, `send_file`, or `send_audio_message`
- **AND** the only WhatsApp-related tool present is `add_to_shopping_list`

