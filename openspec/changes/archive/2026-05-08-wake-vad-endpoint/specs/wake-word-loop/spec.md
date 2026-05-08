## REMOVED Requirements

### Requirement: Wake event triggers a fixed-window capture

**Reason:** Replaced with VAD-endpointed capture (see ADDED below). The fixed `RADIOBOX_WAKE_CAPTURE_MS` window held the satellite for the full 4 s after every wake regardless of how long the user actually spoke; on short utterances ("Stop", "Play Radio 4") this dominated wake-to-music latency. `RADIOBOX_WAKE_CAPTURE_MS` is preserved as a hard cap, not the fixed length.
**Migration:** No external API change. The new requirement adds two env vars (`RADIOBOX_WAKE_VAD_TAIL_MS`, `RADIOBOX_WAKE_VAD_NO_SPEECH_MS`); existing deploys continue to work with sensible defaults.

## ADDED Requirements

### Requirement: Wake event triggers a VAD-endpointed capture

On a wake-word detection above the configured confidence threshold, the service SHALL first pause any active audio playback via the orchestrator (in `alsa` mode only), play an earcon to signal readiness, and then capture an utterance window from the live audio stream. The capture window SHALL begin strictly after the earcon finishes playing (the satellite SHALL block on earcon completion before opening the capture). Capture SHALL end as soon as one of the following occurs, whichever is first: (a) speech-end is detected by the VAD (continuous trailing silence of at least `RADIOBOX_WAKE_VAD_TAIL_MS` once speech has been observed); or (b) the elapsed capture time reaches the hard cap `RADIOBOX_WAKE_CAPTURE_MS`; or (c) no speech is detected within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start, in which case the service SHALL bail out without dispatching. `RADIOBOX_WAKE_CAPTURE_MS` SHALL default to 4000 ms; `RADIOBOX_WAKE_VAD_TAIL_MS` SHALL default to 300 ms; `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` SHALL default to 1500 ms.

#### Scenario: Wake captures speech and endpoints on trailing silence (alsa mode)

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms after the earcon completes, with `S < RADIOBOX_WAKE_CAPTURE_MS`
- **THEN** the service POSTs to the orchestrator `/listening/start` with a 500 ms default timeout
- **AND** plays the earcon WAV after receiving the pause acknowledgement (or after the timeout)
- **AND** blocks on earcon playback completion before opening the capture
- **AND** captures audio in `[T_boop_end, T_boop_end + S + RADIOBOX_WAKE_VAD_TAIL_MS]` (approximately, modulo the VAD chunk granularity)
- **AND** dispatches the captured WAV to `/listen` asynchronously

#### Scenario: Capture is bounded by the hard cap when speech runs long

- **WHEN** the user keeps speaking past `RADIOBOX_WAKE_CAPTURE_MS` after the earcon
- **THEN** the service stops capture at `T_boop_end + RADIOBOX_WAKE_CAPTURE_MS`
- **AND** dispatches the captured WAV to `/listen` regardless of whether trailing silence was observed

#### Scenario: No-speech bail-out when wake fires without an utterance

- **WHEN** the wake word is detected but no speech is observed by the VAD within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start
- **THEN** the service stops capture without writing or dispatching a WAV
- **AND** logs a `wake.no_speech` diagnostic at INFO
- **AND** returns to the listening state

#### Scenario: Sub-threshold input is ignored

- **WHEN** OpenWakeWord reports activity below the configured confidence threshold
- **THEN** the service does not capture an utterance window
- **AND** does not dispatch to the orchestrator

## MODIFIED Requirements

### Requirement: Wakeword service exposes runtime health indicators

The wakeword service SHALL expose a loopback-only `GET /health` endpoint that reports its current runtime readiness without requiring a wake event. The endpoint SHALL return HTTP 200 when the service process is running, even when one or more dependencies are degraded. The response SHALL include at least `running`, `enabled`, `input_mode`, `model`, `confidence`, `capture_ms`, `vad_tail_ms`, `vad_no_speech_ms`, `capture_device`, `capture_device_visible`, `playback_device_visible`, `orchestrator`, and `last_check` fields. The nested `orchestrator` object SHALL include at least `reachable` and `base_url`. The payload MAY include an optional `reason` field for degraded states.

#### Scenario: ALSA mode reports healthy local readiness

- **WHEN** `radiobox-wakeword.service` is active
- **AND** `RADIOBOX_WAKE_ENABLED=true`
- **AND** the service is running in `alsa` mode with visible capture and playback devices
- **AND** the orchestrator health surface is reachable at the configured base URL
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `enabled=true`
- **AND** the response includes `input_mode="alsa"`
- **AND** the response includes `capture_device_visible=true`
- **AND** the response includes `playback_device_visible=true`
- **AND** the response includes `orchestrator.reachable=true`
- **AND** the response includes integer `capture_ms`, `vad_tail_ms`, and `vad_no_speech_ms` fields

#### Scenario: Disabled mode reports disabled without failing the endpoint

- **WHEN** `radiobox-wakeword.service` is active
- **AND** `RADIOBOX_WAKE_ENABLED=false`
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `enabled=false`
- **AND** the response includes `running=true`
- **AND** the response does not require a capture device to be visible

#### Scenario: Fixture mode on a null-audio host remains observable

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the service is running with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** the host exposes no capture or playback ALSA device
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `input_mode="fixture"`
- **AND** the response includes `capture_device_visible=false`
- **AND** the response includes `playback_device_visible=false`
- **AND** the response still exposes the configured orchestrator base URL

#### Scenario: Orchestrator unreachable is reported as degradation, not process failure

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the configured orchestrator URL is unreachable
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `orchestrator.reachable=false`
- **AND** the response includes `running=true`
- **AND** the response includes an explanatory `reason` or equivalent degraded diagnostic
