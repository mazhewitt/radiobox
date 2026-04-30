## MODIFIED Requirements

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
