## MODIFIED Requirements

### Requirement: Health endpoint reports dependency state without gating on it

The orchestrator SHALL expose `GET /health` returning HTTP 200 with a body that reports orchestrator process state and the reachability of each upstream dependency. The endpoint SHALL return 200 even when one or more upstreams are unreachable; readiness facts live in the body, not the status code.

The body shape SHALL include at minimum:

```json
{
  "orchestrator": { "running": true, "version": "<commit-or-build-id>", "started_at": "<iso8601>" },
  "ollama": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "reason"?: string },
  "resolver": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "reason"?: string },
  "tts": { "reachable": bool, "base_url": "...", "last_check": "<iso8601>", "enabled": bool, "reason"?: string }
}
```

#### Scenario: All dependencies reachable

- **WHEN** Ollama, resolver, and TTS are reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `ollama.reachable: true`, `resolver.reachable: true`, and `tts.reachable: true`

#### Scenario: Ollama unreachable, resolver and TTS reachable

- **WHEN** Ollama is unreachable but resolver and TTS are reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `ollama.reachable: false`, `ollama.reason` populated, `resolver.reachable: true`, and `tts.reachable: true`
- **AND** the orchestrator's other endpoints continue to serve

#### Scenario: resolver unreachable, Ollama and TTS reachable

- **WHEN** resolver is unreachable but Ollama and TTS are reachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `resolver.reachable: false`, `resolver.reason` populated, `ollama.reachable: true`, and `tts.reachable: true`
- **AND** playback paths return `resolver_unreachable` when invoked

#### Scenario: TTS unreachable does not fail health

- **WHEN** TTS is enabled but `radiobox-piper.service` is unreachable
- **AND** an operator GETs `/health`
- **THEN** the response is HTTP 200 with `tts.reachable: false` and `tts.reason` populated
- **AND** JSON-only MCP tool calls remain usable

### Requirement: Voice bridge is exposed alongside the MCP surface

The orchestrator SHALL serve `POST /listen` (multipart WAV upload), `POST /say` (`{ "text": string }`), and `POST /voice/warmup` (no body) so the laptop CLI can drive the speech-understanding pipeline server-side. Successful `/listen` and `/say` responses SHALL include the resolved tool call, the resolved entity, and the playback/control/search result. When `RADIOBOX_TTS_ENABLED=true`, `/listen` and `/say` SHALL also attempt spoken confirmations or error messages through the local TTS service and include a `tts` diagnostic object when speech was attempted.

#### Scenario: POST /listen runs the full pipeline with spoken confirmation enabled

- **WHEN** an operator POSTs a WAV saying "play Radio 4" to `/listen`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** resolver, Ollama, and TTS are reachable from the orchestrator
- **THEN** the orchestrator runs voice → tool-call → optional spoken confirmation → resolver playback
- **AND** the response is HTTP 200 with `{ "ok": true, "tool": "play_live_radio", "result": { "heard_text": "...", "station_id": "bbc_radio_fourfm", "tier": "tier2", "state": "playing", "tts": { ... } }, "error": null }`
- **AND** the response does not contain a `stream_url`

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

## ADDED Requirements

### Requirement: Direct MCP tools do not speak by default

The orchestrator SHALL keep `/mcp/tools/*` endpoints free of TTS side effects by default. Spoken responses are attached to voice bridge endpoints (`/listen`, `/say`) so MCP clients can call tools without causing unexpected audible output.

#### Scenario: MCP play call remains JSON-only

- **WHEN** an MCP client POSTs `{ "station": "Radio 4", "heard_text": "play radio four" }` to `/mcp/tools/play_live_radio`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator delegates playback to resolver `/play`
- **AND** it returns the standard JSON envelope
- **AND** it does not call the TTS service
