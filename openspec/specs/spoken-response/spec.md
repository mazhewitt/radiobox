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

Confirmation timing SHALL depend on the resolved playable:
- for `ResolvedPlayable::LiveStation(_)` and canonical `ResolvedPlayable::Podcast(_)`, the orchestrator MAY speak a short confirmation before invoking resolver `/play`
- for `ResolvedPlayable::Programme(_)`, the orchestrator SHALL invoke resolver `/play` first and SHALL speak the confirmation only if playback succeeds

When command execution fails in `/listen` or `/say`, the orchestrator SHALL still attempt a short user-safe error message even if it already attempted a confirmation utterance earlier in the same request.

#### Scenario: Voice live-radio command speaks before playback starts

- **WHEN** an operator POSTs `{ "text": "play Radio 4" }` to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the utterance resolves to `play_live_radio` for `bbc_radio_fourfm`
- **THEN** the orchestrator asks TTS to speak a short confirmation before invoking resolver `/play`
- **AND** the BBC stream starts only after the TTS call returns

#### Scenario: Voice programme fallback speaks only after playback succeeds

- **WHEN** an operator POSTs a voice request that resolves to `ResolvedPlayable::Programme(_)`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the resolver successfully starts playback for that on-demand request
- **THEN** the orchestrator invokes resolver `/play` before asking TTS to speak the confirmation
- **AND** the confirmation is only spoken after the successful playback result is known

#### Scenario: Voice failure still speaks a safe error after a prior confirmation attempt

- **WHEN** an operator POSTs a voice request to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the orchestrator already attempted a confirmation utterance earlier in the same request
- **AND** command execution then fails with a typed error such as `unknown_entity` or `resolver_unreachable`
- **THEN** the orchestrator returns the existing typed error JSON envelope
- **AND** it asks TTS to speak a short user-safe error message that does not include stack traces or upstream internals

### Requirement: TTS failures do not override command outcomes

TTS SHALL be best-effort for confirmations and error speech. A failed TTS attempt SHALL NOT turn a successful playback, pause, stop, search, or now-playing command into a failed command response, and it SHALL NOT replace the primary typed error for a failed command. The response envelope SHALL include TTS diagnostics whenever TTS was attempted.

When both confirmation speech and error speech are attempted in the same `/say` or `/listen` request, the response SHALL preserve backward compatibility for existing single-attempt readers and SHALL also expose both attempts in an additive diagnostic shape.

#### Scenario: Playback succeeds but confirmation fails

- **WHEN** `/say` resolves and starts BBC Radio 4 successfully
- **AND** the TTS confirmation fails with `playback_failed`
- **THEN** the `/say` response remains successful for `play_live_radio`
- **AND** the response includes a `tts` diagnostic showing the failed speech attempt

#### Scenario: Command fails after a prior confirmation attempt and reports both TTS attempts

- **WHEN** `/say` attempts a confirmation utterance for a voice command
- **AND** the command then fails with a typed error response
- **AND** the orchestrator attempts a second TTS call for the safe error message
- **THEN** the HTTP response remains the original typed command failure
- **AND** the response includes a `tts` diagnostic for the final TTS attempt
- **AND** the response also includes additive diagnostics for both the confirmation and error speech attempts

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

