# spoken-response Specification

## Purpose

The system SHALL synthesise and play spoken responses (confirmations and error messages) to the user during voice-controlled interactions, without interfering with the primary JSON response or disrupting playback outcomes.

## Requirements

### Requirement: Orchestrator delegates speech synthesis to a local TTS service

The orchestrator SHALL provide a `tts.speak(text)` abstraction that calls a local TTS service and blocks until synthesis and playback have completed or failed. The abstraction SHALL use logical text only; it SHALL NOT expose audio device details to voice-pipeline callers.

#### Scenario: Text is spoken successfully

- **WHEN** the orchestrator calls `tts.speak("Playing Radio 4")`
- **AND** the TTS service is reachable and its audio backend is available
- **THEN** the TTS service synthesises and plays the utterance locally
- **AND** the call returns success with `duration_ms`, `voice`, `audio_out`, and `chars`

#### Scenario: TTS service is unreachable

- **WHEN** the orchestrator calls `tts.speak("Sorry, I cannot reach Radio 4")`
- **AND** the TTS service is not reachable at `${RADIOBOX_TTS_URL}`
- **THEN** the call returns a typed `tts_unreachable` error
- **AND** the orchestrator process remains running

### Requirement: Voice bridge uses spoken responses when enabled

When `RADIOBOX_TTS_ENABLED=true`, `/listen` and `/say` voice-bridge flows SHALL use `tts.speak` for concise confirmations and error messages. The spoken text SHALL be derived from the resolved command or typed error; it SHALL NOT include stream URLs, credentials, tokens, or raw upstream debug output.

#### Scenario: Voice play command speaks before playback starts

- **WHEN** an operator POSTs `{ "text": "play Radio 4" }` to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the utterance resolves to `play_live_radio` for `bbc_radio_fourfm`
- **THEN** the orchestrator asks TTS to speak a short confirmation before invoking resolver `/play`
- **AND** the BBC stream starts only after the TTS call returns

#### Scenario: Voice error command speaks a safe error message

- **WHEN** an operator POSTs `{ "text": "play Station Xyzzy" }` to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator returns the existing typed `unknown_entity` JSON envelope
- **AND** it asks TTS to speak a short user-safe message that does not include stack traces or upstream internals

### Requirement: TTS failures do not override command outcomes

TTS SHALL be best-effort for confirmations. A failed TTS confirmation SHALL NOT turn a successful playback, pause, stop, search, or now-playing command into a failed command response. The response envelope SHALL include TTS diagnostics when TTS was attempted.

#### Scenario: Playback succeeds but confirmation fails

- **WHEN** `/say` resolves and starts BBC Radio 4 successfully
- **AND** the TTS confirmation fails with `playback_failed`
- **THEN** the `/say` response remains successful for `play_live_radio`
- **AND** the response includes a `tts` diagnostic showing the failed speech attempt

#### Scenario: Command fails and error speech also fails

- **WHEN** `/listen` fails because Ollama is unreachable
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the TTS service is also unreachable
- **THEN** the HTTP response remains the original `ollama_unreachable` error
- **AND** the response includes a TTS diagnostic instead of replacing the primary error

### Requirement: Direct MCP tool calls are JSON-only by default

Direct `/mcp/tools/*` calls SHALL NOT produce spoken side effects by default. Spoken responses SHALL be attached to voice bridge entry points (`/listen` and `/say`) unless an explicit future API adds a speech flag.

#### Scenario: MCP client starts playback without speaking

- **WHEN** an MCP client POSTs to `/mcp/tools/play_live_radio`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **THEN** the orchestrator delegates playback to resolver `/play`
- **AND** the orchestrator does not call `tts.speak`
- **AND** the response is the standard JSON envelope
