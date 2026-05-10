## MODIFIED Requirements

### Requirement: Voice bridge uses spoken responses when enabled

When `RADIOBOX_TTS_ENABLED=true`, `/listen` and `/say` voice-bridge flows SHALL use `tts.speak` for concise confirmations and error messages. The spoken text SHALL be derived from the resolved command or typed error; it SHALL NOT include stream URLs, credentials, tokens, or raw upstream debug output.

Confirmation timing SHALL depend on the resolved playable:
- for `ResolvedPlayable::LiveStation(_)` and canonical `ResolvedPlayable::Podcast(_)`, the orchestrator SHALL run the confirmation speech concurrently with the resolver `/play` invocation. The two stages SHALL be driven from the same task via structured concurrency (e.g. `tokio::join!`) so a TTS failure does not cancel the resolver call and the resolver's outcome remains authoritative for the response envelope.
- for `ResolvedPlayable::Programme(_)`, the orchestrator SHALL invoke resolver `/play` first and SHALL speak the confirmation only if playback succeeds.
- for post-action commands (`stop`, `pause`, `resume`, `stop_everything`), the orchestrator SHALL run the confirmation speech concurrently with the resolved command, on the same structured-concurrency basis as `LiveStation`. The post-action command's outcome remains authoritative.

When command execution fails in `/listen` or `/say`, the orchestrator SHALL still attempt a short user-safe error message even if it already attempted a confirmation utterance earlier in the same request. When a confirmation ran concurrently with a resolver/command call that subsequently failed, the orchestrator SHALL preserve the confirmation TTS diagnostic in addition to attempting the error speech.

#### Scenario: Voice live-radio command speaks concurrently with playback start

- **WHEN** an operator POSTs `{ "text": "play Radio 4" }` to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the utterance resolves to `play_live_radio` for `bbc_radio_fourfm`
- **THEN** the orchestrator launches the TTS confirmation and the resolver `/play` call as a single structured-concurrency unit
- **AND** the resolver `/play` call begins before the TTS confirmation has completed
- **AND** the response is sent only after both arms complete (or the resolver arm fails)
- **AND** the response wall-clock is approximately `max(tts_duration, resolve_duration)` rather than their sum

#### Scenario: Voice programme fallback speaks only after playback succeeds

- **WHEN** an operator POSTs a voice request that resolves to `ResolvedPlayable::Programme(_)`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the resolver successfully starts playback for that on-demand request
- **THEN** the orchestrator invokes resolver `/play` before asking TTS to speak the confirmation
- **AND** the confirmation is only spoken after the successful playback result is known

#### Scenario: Stop command speaks concurrently with the stop call

- **WHEN** an operator POSTs `{ "text": "stop" }` to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the utterance resolves to `playback_control(stop)`
- **THEN** the orchestrator launches the TTS confirmation ("Stopped.") and the resolver stop call as a single structured-concurrency unit
- **AND** the resolver stop call begins before the TTS confirmation has completed
- **AND** the response wall-clock is approximately `max(tts_duration, stop_duration)` rather than their sum

#### Scenario: Voice failure still speaks a safe error after a prior confirmation attempt

- **WHEN** an operator POSTs a voice request to `/say`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the orchestrator already attempted a confirmation utterance (concurrently with or before the resolver call)
- **AND** command execution then fails with a typed error such as `unknown_entity` or `resolver_unreachable`
- **THEN** the orchestrator returns the existing typed error JSON envelope
- **AND** it asks TTS to speak a short user-safe error message that does not include stack traces or upstream internals
- **AND** the response retains the prior confirmation TTS diagnostic in the additive diagnostic shape

## ADDED Requirements

### Requirement: Canned-WAV short-circuit for known confirmation phrases

The orchestrator's `tts.speak` abstraction SHALL recognise a closed set of canonical confirmation phrases that have a corresponding pre-baked WAV in the satellite's `sounds/canned/` manifest, and SHALL trigger satellite-local canned playback (via the satellite's `POST /play-canned/<id>` endpoint) instead of invoking the live Piper TTS service for those phrases. The closed set SHALL include at minimum: every `playing_radio_*` and `playing_asian_network` phrase listed under `[live_radio]` in `sounds/canned/manifest.toml`, and every phrase under `[playback]` (`stopped`, `paused`, `resumed`).

Phrase matching SHALL be exact (case- and punctuation-sensitive) against the strings produced by the orchestrator's `confirmation_for_*` builders. Drift between the lookup table and the manifest SHALL be detectable at test time: a build-time test SHALL assert that every short-circuit-enabled phrase id present in the lookup table also exists in the manifest (and conversely, that every `[live_radio]`/`[playback]` id in the manifest is either present in the table or explicitly excluded).

When the satellite returns 404 (`unknown_canned_id`) or 503 (manifest empty), the orchestrator SHALL fall back to the live Piper `tts.speak` path and SHALL log a `tts.canned_fallback` warning identifying the id and the fallback reason. Satellite RPC failures (network errors, timeouts) SHALL be treated identically to a Piper failure for diagnostic purposes — best-effort, non-fatal to the primary command outcome.

The TTS diagnostic returned for a successful canned short-circuit SHALL set `voice="canned"` so log-mining can distinguish canned from Piper rendering. `duration_ms` SHALL reflect the satellite RPC time (typically <20 ms), not the WAV playback duration.

#### Scenario: Live-radio confirmation skips Piper when canned WAV exists

- **WHEN** the orchestrator calls `tts.speak("Playing Radio 4.")`
- **AND** `RADIOBOX_TTS_ENABLED=true`
- **AND** the lookup table maps "Playing Radio 4." to canned id `playing_radio_4`
- **AND** the satellite `/play-canned/playing_radio_4` endpoint returns 202
- **THEN** the orchestrator does NOT call the Piper `/speak` endpoint
- **AND** the call returns success with `voice="canned"` and `duration_ms` reflecting the RPC duration

#### Scenario: Stop confirmation skips Piper when canned WAV exists

- **WHEN** the orchestrator calls `tts.speak("Stopped.")` after a successful `playback_control(stop)`
- **AND** the lookup table maps "Stopped." to canned id `stopped`
- **THEN** the orchestrator POSTs to the satellite `/play-canned/stopped` endpoint
- **AND** does NOT call the Piper `/speak` endpoint

#### Scenario: Unknown canned id falls back to Piper

- **WHEN** the orchestrator calls `tts.speak("Playing Some New Station.")` for which no canned WAV exists
- **AND** the lookup table contains no entry for that text
- **THEN** the orchestrator calls the Piper `/speak` endpoint as today
- **AND** the TTS diagnostic reports `voice` from the Piper response (not `"canned"`)

#### Scenario: Satellite returns 404 and orchestrator falls back to Piper

- **WHEN** the orchestrator calls `tts.speak("Playing Radio 4.")`
- **AND** the lookup table maps it to canned id `playing_radio_4`
- **AND** the satellite returns 404 `{"error": "unknown_canned_id", "id": "playing_radio_4"}` (e.g. baked WAV missing from satellite image)
- **THEN** the orchestrator falls back to calling Piper `/speak` with the original text
- **AND** logs a `tts.canned_fallback` warning with id `playing_radio_4` and reason `unknown_canned_id`
- **AND** returns the TTS diagnostic from the Piper attempt

#### Scenario: Manifest drift is caught by a build-time test

- **WHEN** the lookup table contains a phrase id (e.g. `playing_radio_4`) that does not appear in `sounds/canned/manifest.toml`
- **THEN** the build-time test `tts_canned_lookup_matches_manifest` fails
- **AND** the failure message names the offending id and which side of the drift it occurred on
