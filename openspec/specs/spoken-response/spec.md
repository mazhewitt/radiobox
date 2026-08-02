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

A failure to reach the service and a failure to answer in time SHALL be distinguishable typed errors, not collapsed into one. Because `/speak` blocks until playback completes, a slow-but-working service is an ordinary condition — reporting it as "unreachable" sends diagnosis at a healthy service, which is what happened when the two shared a kind. The timeout budget applies from connection through response-body read, so a stall at any point in that window SHALL report as a timeout.

#### Scenario: TTS service is unreachable

- **WHEN** the orchestrator calls `tts.speak("Sorry, I cannot reach Radio 4")`
- **AND** the TTS service is not reachable at `${RADIOBOX_TTS_URL}`
- **THEN** the call returns a typed `tts_unreachable` error
- **AND** the orchestrator process remains running

#### Scenario: TTS service is reachable but does not answer in time

- **WHEN** the orchestrator calls `tts.speak(...)` on a spoken answer whose synthesis and playback exceed `${RADIOBOX_TTS_TIMEOUT_SECS}`
- **AND** the TTS service is reachable and accepts the connection
- **THEN** the call returns a typed `tts_timeout` error, distinct from `tts_unreachable`
- **AND** the error message identifies the elapsed budget rather than describing the service as unreachable
- **AND** this holds whether the stall occurred before any response was received or partway through reading the response body
- **AND** the orchestrator process remains running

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

### Requirement: Timer acknowledgements use canned WAVs, not Piper

For timer acknowledgements where the spoken text is fully fixed at deploy time, the orchestrator SHALL use pre-generated canned WAV files instead of invoking Piper TTS. This SHALL provide instant acknowledgement (no Piper synthesis latency, no TTS-service round-trip) and SHALL work even if the Piper container is unavailable.

The required canned WAVs SHALL be:
- "Timer set for one minute" through "Timer set for sixty minutes" (and common longer durations: 90m, 2h)
- "Timer cancelled"
- "Timer paused"
- "Timer resumed"
- "Added one minute" through "Added thirty minutes" (extension acknowledgements)
- "No timer running"
- "Stopped everything"

> The `i-didnt-catch-that.wav` asset was baked alongside the timer set above (it lived in `sounds/canned/manifest.toml` for the original pre-parser reject path). With the Gemma-tool dispatch (Decision 1, revised), no code path emits this WAV — the orchestrator returns whatever tool Gemma selected, including refusals via the existing no-tool-call error response. The WAV remains in the satellite image as a no-op; remove it from the manifest in a follow-up if it stays unreferenced.

Canned WAVs SHALL be generated at image build time using the same Piper voice configured for the deployment, ensuring consistent vocal identity between canned and dynamic responses. They SHALL be served by the satellite's existing canned-ack playback handler (the same one used today for wake-word "I heard you" acks), with the WAV filename selected by the orchestrator's tool-dispatch arms in `execute_voice_resolved_command`.

> **Implementation note (open follow-up):** today the satellite's canned-ack handler picks a *random* WAV from a manifest. For timer commands the orchestrator returns a *specific* `canned_ack` filename in the response (e.g. `timer-set-10-minutes.wav`). Wiring the satellite to play that named WAV on demand requires either a new `POST /canned/play { wav_file }` endpoint mirroring the chime pattern, or having the orchestrator drive the satellite via the existing pipeline. This is documented as a follow-up in `tasks.md`; the WAVs themselves ship in the satellite image regardless.

#### Scenario: Timer set ack carries a canned WAV filename in the response

- **WHEN** Gemma emits `start_timer(duration_secs=600)` and the orchestrator dispatches it
- **THEN** the response envelope includes `canned_ack: "timer-set-10-minutes.wav"`
- **AND** the orchestrator does NOT invoke Piper for this acknowledgement
- **AND** the WAV is present at `/opt/radiobox/canned/timer-set-10-minutes.wav` inside the satellite image

#### Scenario: Cancel ack with Piper container down

- **GIVEN** the Piper container is stopped or unreachable
- **WHEN** the orchestrator handles a `cancel_timer` tool call
- **THEN** the response envelope carries `canned_ack: "timer-cancelled.wav"`
- **AND** the operation completes successfully
- **AND** no Piper-related error is logged (because Piper was never called for this command)

### Requirement: Variable-duration timer responses use Piper synthesis

For timer responses where the spoken text contains a variable duration that cannot be enumerated at build time (e.g. "4 minutes and 5 seconds remaining"), the orchestrator SHALL invoke the existing Piper TTS path. The TTS-failure handling defined elsewhere in this capability SHALL apply unchanged — a Piper failure SHALL NOT cause the underlying timer query to fail.

#### Scenario: How-long-left query uses Piper

- **WHEN** the user says "how long left" and a timer has 245s remaining
- **THEN** the orchestrator computes the human-readable phrase "4 minutes and 5 seconds"
- **AND** invokes Piper to speak the phrase
- **AND** if Piper succeeds, the user hears the duration
- **AND** if Piper fails, the response envelope includes the TTS diagnostic and the timer query is still considered successful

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

### Requirement: Piper-fallback path cancels the satellite's deferred ack

When the orchestrator's `dispatch_confirmation` (and `speak_error`) decides to render a confirmation as Piper-rendered prose — i.e. the canned short-circuit returned `None` (no canned id, satellite 404, satellite 503, or satellite RPC error) and the call is about to fall through to the Piper `tts.speak` path — the orchestrator SHALL issue a best-effort `POST /cancel-ack` to the satellite **before** invoking Piper. The cancel SHALL be fire-and-forget with respect to the Piper request: the Piper call SHALL NOT wait for the cancel response, and a failed or slow cancel SHALL NOT delay or fail the Piper response.

The cancel SHALL be issued from both `dispatch_confirmation` (confirmation prose path) and `speak_error` (error prose path), because both route through Piper and both are vulnerable to colliding with the satellite's deferred speech ack at `T_end + RADIOBOX_ACK_GRACE_MS`.

The cancel call SHALL be omitted on the canned short-circuit success path — the existing `POST /play-canned/<id>` already cancels the deferred ack (per the wake-word-loop capability's "Speech-end tick and deferred speech ack" requirement); a redundant cancel would add no value and would log an extra (harmless but noisy) cancel.

A cancel transport failure (network error, timeout, non-2xx response) SHALL be logged at WARN with event `ack.cancel_failed` and SHALL NOT propagate to the Piper call site. The TTS diagnostic returned by `dispatch_confirmation` / `speak_error` SHALL reflect only the Piper attempt outcome — the cancel's success or failure SHALL NOT be reflected in the TTS diagnostic.

#### Scenario: Piper fallback issues cancel-ack before speaking

- **WHEN** the orchestrator calls `dispatch_confirmation("Mr Green collection is next Saturday, the 30th of May.")`
- **AND** the canned lookup table contains no entry for that text
- **THEN** the orchestrator POSTs `/cancel-ack` to the satellite as a fire-and-forget call
- **AND** the orchestrator invokes the Piper `/speak` endpoint with the original text without waiting for the cancel response
- **AND** the satellite cancels the pending deferred-ack timer (no ack WAV plays for this turn)
- **AND** the user hears only the Piper-rendered prose (no overlapping `aye_alright` / `right_you_are` / `will_do`)

#### Scenario: Piper fallback after canned 404 issues cancel-ack

- **WHEN** the orchestrator calls `dispatch_confirmation("Playing Radio 4.")`
- **AND** the canned lookup maps it to id `playing_radio_4`
- **AND** the satellite returns 404 (`unknown_canned_id`) — the baked WAV is missing from the satellite image
- **THEN** the orchestrator logs `tts.canned_fallback` per the existing requirement
- **AND** the orchestrator POSTs `/cancel-ack` to the satellite before falling through to Piper
- **AND** the orchestrator invokes the Piper `/speak` endpoint with the original text

#### Scenario: Successful canned short-circuit does NOT issue cancel-ack

- **WHEN** the orchestrator calls `dispatch_confirmation("Playing Radio 4.")`
- **AND** the satellite `/play-canned/playing_radio_4` endpoint returns 202
- **THEN** the orchestrator does NOT POST `/cancel-ack` (the canned dispatch already cancels the deferred ack on the satellite per the wake-word-loop spec)
- **AND** the call returns with `voice="canned"`

#### Scenario: Error prose path also issues cancel-ack

- **WHEN** the orchestrator calls `speak_error("I didn't catch that.")`
- **THEN** the orchestrator POSTs `/cancel-ack` to the satellite as a fire-and-forget call
- **AND** the orchestrator invokes the Piper `/speak` endpoint with the original text
- **AND** the user hears only the Piper-rendered error prose (no overlapping deferred ack)

#### Scenario: Cancel-ack transport failure does not affect Piper outcome

- **WHEN** the orchestrator is about to fall through to Piper for a dynamic-prose confirmation
- **AND** the `POST /cancel-ack` call fails (network error, timeout, non-2xx)
- **THEN** the orchestrator logs `ack.cancel_failed` at WARN with the underlying error
- **AND** the orchestrator still invokes the Piper `/speak` endpoint with the original text
- **AND** the TTS diagnostic returned to the caller reflects only the Piper attempt (not the cancel failure)

### Requirement: Light-control success and failure responses use Piper synthesis

Spoken confirmations for the `control_lights` skill SHALL be produced via the existing live Piper TTS surface (the same path used by weather, variable-duration timer responses, and other parameterised confirmations). Light-control responses SHALL NOT be served from the canned-WAV short-circuit pool — the set of `{zone × state}` combinations is expected to grow as additional zones are added, and a live-synthesis path keeps the deploy step from acquiring a per-zone bake artifact.

#### Scenario: Success template synthesised live
- **WHEN** a zone command succeeds and the orchestrator needs to confirm
- **THEN** the orchestrator submits `"{zone} lights {state}"` to Piper and dispatches the resulting WAV to the satellite

#### Scenario: Failure template synthesised live
- **WHEN** every device in a zone fails and the orchestrator needs to surface the failure
- **THEN** the orchestrator submits `"{zone} lights aren't responding"` to Piper and dispatches the resulting WAV to the satellite

### Requirement: Light-control spoken confirmations do not block the device command

The orchestrator SHALL issue the underlying Shelly / Hue device command(s) and the Piper synthesis request such that the device command is not gated on TTS readiness. The user-observable bulb-state change SHALL occur within the existing zone-level latency budget regardless of Piper cold-start jitter or queue depth.

#### Scenario: Piper is cold but the lights still flip on time
- **WHEN** the user says "kitchen lights on" after a long idle period and Piper has fully cold-started
- **THEN** the Shelly relays flip within the zone latency budget, and the spoken confirmation arrives some time later when Piper completes synthesis

### Requirement: Spoken responses carry their originating turn epoch and superseded responses do not reach the speaker

Every spoken or canned response the orchestrator produces SHALL be associated with the **epoch** of the turn that produced it. The epoch is the monotonic per-turn liveness token minted at wake-detect and owned by the orchestrator's `Conversation` entity (see the `wake-word-loop` capability's per-turn epoch requirement). The system SHALL guarantee that **at most one turn's response reaches the speaker**: when a newer turn has superseded an older one, the older turn's response SHALL NOT play, even if the older turn's resolve/synthesis completed after the newer turn began.

The two spoken-output paths reach the speaker by different routes, so each is gated at the point that owns its audio. A response is *superseded* when its turn epoch is older than the active epoch at the moment the response would play:

- **Canned short-circuit (`POST /play-canned/<id>`)** flows through the satellite, which owns the speaker sink. The orchestrator SHALL stamp the originating turn epoch on the request, and the **satellite** SHALL drop a stale-epoch request (no audio) — so that a slow orchestrator round-trip cannot cause two overlapping canned responses.
- **Piper prose (`/speak`)** does NOT flow through the satellite (it is synthesised and played by the separate Piper TTS service). The **orchestrator** SHALL therefore gate this path at the dispatch point: before invoking Piper for a turn's answer, it SHALL compare the turn's epoch against the live `Conversation` epoch and SHALL skip synthesis when the turn has been superseded. The orchestrator MAY still propagate the epoch to the Piper service as metadata, but the authoritative Piper gate is the orchestrator-side supersede check.

This split does not change the orchestrator's response envelope or its TTS diagnostics — the epoch is dispatch metadata; a dropped-at-satellite canned response is reported by the satellite, and a skipped-at-orchestrator Piper response is reflected in the orchestrator's TTS diagnostic, not by turning the command into a failure.

This guarantee is the single-response half of reifying the conversation entity; it covers the overlapping-response bug where a slow turn plus an impatient retry produced two responses colliding on the speaker.

#### Scenario: Stale-epoch confirmation is dropped instead of overlapping

- **WHEN** turn 1 (epoch E1) runs the slow LLM fallthrough and the user re-asks, minting turn 2 (epoch E2 > E1)
- **AND** turn 1's resolve finally completes and the orchestrator POSTs `/play-canned/<id>` stamped with epoch E1
- **AND** the satellite's active epoch is already E2
- **THEN** the satellite does NOT play turn 1's response
- **AND** only turn 2's response reaches the speaker
- **AND** the satellite logs the dropped-stale-response diagnostic with both epochs

#### Scenario: Current-epoch response plays normally

- **WHEN** the orchestrator POSTs `/play-canned/<id>` stamped with epoch E (or invokes Piper `/speak` for the turn whose epoch is E)
- **AND** the active epoch is still E (no superseding wake has occurred)
- **THEN** the response plays as today — the satellite plays the canned WAV; the orchestrator invokes Piper
- **AND** the response envelope and TTS diagnostics are unchanged from the pre-epoch behaviour

#### Scenario: Superseded Piper prose is skipped at the orchestrator

- **WHEN** turn 1 (epoch E1) falls through to Piper prose and, while turn 1 is still resolving/synthesising, a new wake mints turn 2 (epoch E2 > E1) so the live `Conversation` epoch advances to E2
- **AND** turn 1 reaches its Piper `/speak` dispatch point
- **THEN** the orchestrator observes that turn 1's epoch is older than the live epoch and SKIPS the Piper synthesis for turn 1
- **AND** turn 1's prose never reaches the Piper service or the speaker
- **AND** the skip is reflected in turn 1's TTS diagnostic rather than as a command failure

#### Scenario: Superseding wake silences the prior turn's in-flight canned playback

- **WHEN** turn 1's canned response has begun playing on the satellite speaker
- **AND** a new wake fires, minting turn 2 with a newer epoch, and the satellite's active epoch advances
- **THEN** the satellite stops turn 1's still-playing response on supersede
- **AND** turn 2's response is the only one the user continues to hear

