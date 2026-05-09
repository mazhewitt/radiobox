## ADDED Requirements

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

## MODIFIED Requirements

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
