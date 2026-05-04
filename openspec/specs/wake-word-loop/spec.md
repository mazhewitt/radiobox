# wake-word-loop Specification

## Purpose
TBD - created by archiving change wake-word-mic-loop. Update Purpose after archive.
## Requirements
### Requirement: Continuous mic capture with wake-word detection

The wakeword service SHALL run a continuous audio capture loop against a configured ALSA capture device and SHALL evaluate the captured audio in near real-time with an OpenWakeWord model. While running, the service MUST NOT require any other service to be reachable, and SHALL continue listening across transient orchestrator outages.

#### Scenario: Service starts and remains in listening state

- **WHEN** `radiobox-wakeword.container` is started with `RADIOBOX_WAKE_ENABLED=true` and a valid capture device
- **THEN** the service initialises OpenWakeWord with the configured model
- **AND** opens the configured ALSA capture device for read
- **AND** enters a continuous detect loop that does not exit on transient errors

#### Scenario: Orchestrator unreachable does not crash the loop

- **WHEN** the wakeword service is running
- **AND** the orchestrator is unreachable on its loopback URL
- **THEN** the service continues capturing and detecting
- **AND** logs the dispatch failure as a diagnostic
- **AND** returns to the listening state without exiting

### Requirement: Wake event triggers a fixed-window capture

On a wake-word detection above the configured confidence threshold, the service SHALL first pause any active audio playback via the orchestrator (in `alsa` mode only), play an earcon to signal readiness, and then capture a fixed-duration utterance window from the live audio stream. The capture window SHALL begin strictly after the earcon finishes playing (the satellite SHALL block on earcon completion before opening the capture). The window length SHALL be configurable via `RADIOBOX_WAKE_CAPTURE_MS` and default to 4000 ms.

#### Scenario: Wake captures the configured window after pause and earcon (alsa mode)

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** `RADIOBOX_WAKE_CAPTURE_MS=4000`
- **THEN** the service POSTs to the orchestrator `/listening/start` with a 500 ms default timeout
- **AND** plays the earcon WAV after receiving the pause acknowledgement (or after the timeout)
- **AND** blocks on earcon playback completion (`sounddevice.wait()`) before opening the capture
- **AND** captures audio in `[T_boop_end, T_boop_end + 4000ms]`
- **AND** writes a single mono WAV buffer at the model's expected sample rate
- **AND** dispatches the WAV to the orchestrator's `/listen` endpoint asynchronously

#### Scenario: Sub-threshold input is ignored

- **WHEN** OpenWakeWord reports activity below the configured confidence threshold
- **THEN** the service does not capture an utterance window
- **AND** does not dispatch to the orchestrator

### Requirement: Wake captures dispatch to orchestrator /listen

For each successfully captured utterance window, the service SHALL POST the WAV to the orchestrator's `/listen` endpoint as a multipart upload, including the diagnostic field `source=wakeword` and capture metadata (`capture_ms`, `wake_confidence`, `wake_model`). The service SHALL NOT retry on failure.

#### Scenario: Successful dispatch produces playback

- **WHEN** a captured utterance window says "play Radio 4"
- **AND** the orchestrator, Ollama, and resolver are reachable
- **THEN** the service POSTs the WAV to `/listen` with `source=wakeword` and capture metadata
- **AND** the orchestrator runs the standard voice pipeline and returns its envelope
- **AND** the resolver begins Radio 4 playback

#### Scenario: Dispatch failure is dropped, not retried

- **WHEN** the service POSTs a captured WAV to `/listen`
- **AND** the orchestrator returns HTTP 5xx or the request times out
- **THEN** the service logs the failure as a diagnostic
- **AND** does not retry the same captured WAV
- **AND** returns immediately to the listening state

### Requirement: Fixture input mode for CI and laptop dev

The service SHALL support a fixture input mode selected via `RADIOBOX_WAKE_INPUT=fixture`, in which a WAV file path read from `RADIOBOX_WAKE_FIXTURE_PATH` is fed through the same OpenWakeWord pipeline as live ALSA input. In fixture mode, the service SHALL skip the `/listening/start` POST so satellite unit tests remain self-contained without requiring a reachable orchestrator. The earcon SHALL still be attempted (and failure SHALL be logged silently when no audio device is present). The canonical fixture WAV checked into the repository (`sounds/wake-play-radio4.wav`) SHALL be a real human-voice recording — not synthesized speech — so that the verifier's confidence threshold reflects production detection rather than a synthesized-speech accommodation.

#### Scenario: Fixture mode produces a deterministic round-trip

- **WHEN** the service is started with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing a wake word followed by "play Radio 4"
- **THEN** OpenWakeWord detects the wake word in the fixture stream
- **AND** the service captures the post-wake window from the same fixture
- **AND** POSTs the captured WAV to `/listen` with `source=wakeword`

#### Scenario: Fixture mode skips /listening/start and dispatches with earcon attempt

- **WHEN** the service is started with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing a wake word followed by "play Radio 4"
- **THEN** OpenWakeWord detects the wake word in the fixture stream
- **AND** the service does NOT POST to `/listening/start`
- **AND** the service attempts to play the earcon WAV (succeeds if an output device exists, logs and continues otherwise)
- **AND** dispatches the fixture WAV to `/listen` with `source=wakeword`

#### Scenario: Fixture mode starts cleanly on a guest with no /dev/snd

- **WHEN** the service runs with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** the host exposes no `/dev/snd` (e.g. Lima vz CI guest)
- **THEN** the service starts and runs the fixture without error
- **AND** the earcon playback via `sounddevice` fails silently (no output device) but does not crash the service
- **AND** the wakeword container does not require any audio device passthrough to function

#### Scenario: Fixture mode does not require a mic device

- **WHEN** the service runs with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** no ALSA capture device is available on the host
- **THEN** the service starts and runs the fixture without error

#### Scenario: Canonical fixture is a real-voice recording

- **WHEN** an operator inspects `sounds/wake-play-radio4.wav`
- **THEN** the file is a recording of a human voice saying the wake word followed by "play Radio 4"
- **AND** OpenWakeWord detects the wake word in this fixture at a confidence ≥ the production threshold configured in `RADIOBOX_WAKE_CONFIDENCE`
- **AND** the verifier's fixture round-trip probe uses the production threshold (not a synthesized-speech accommodation value)

### Requirement: CLI WAV-file entrypoint is preserved

The orchestrator CLI `radiobox listen <wav>` entrypoint SHALL remain available alongside the live wake-word loop, so developers can drive the voice pipeline without a mic or wake-word service.

#### Scenario: WAV-file CLI works with wakeword service running

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the operator runs `radiobox listen sounds/play-radio-4.wav`
- **THEN** the CLI POSTs to `/listen` with `source=cli` and runs the full pipeline
- **AND** the wakeword service is unaffected

### Requirement: Wake-word fixture stop validates active-playback command dispatch

The wake-word fixture test suite SHALL include a fixture-mode check that starts playback, feeds a wake-word stop fixture through `radiobox-wakeword.service`, and verifies that playback stops through the standard `/listen` path. Because fixture mode skips `/listening/start`, this E2E SHALL also include an `alsa`-mode (or live wakeword container) variant that exercises the full pause/earcon/dispatch sequence and confirms `/unpause` is NOT called after a Stop command.

#### Scenario: Fixture wake stop dispatches and stops playback

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** `radiobox-wakeword.service` is restarted with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing the wake phrase followed by "stop"
- **THEN** wakeword logs report a wake detection above the configured threshold
- **AND** wakeword logs report `dispatch to .../listen ok`
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the orchestrator does NOT call resolver `/unpause` after the stop command

#### Scenario: Live-mode wake stop pauses, plays boop, captures, stops, does not unpause

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** the wakeword service is running in `alsa` mode and a wake event is triggered (live mic or injected via ALSA loopback)
- **AND** the captured utterance resolves to `Playback(Stop)`
- **THEN** wakeword logs report calling `/listening/start` and receiving `paused: true`
- **AND** wakeword logs report the earcon playback completing before capture opens
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the orchestrator does NOT call resolver `/unpause` after the stop command

#### Scenario: Missing wake stop fixture is an explicit skip

- **WHEN** the wake-word fixture stop E2E is run
- **AND** the configured wake stop fixture is absent on the guest
- **THEN** the test exits successfully with a `skip:` message naming the missing fixture path
- **AND** the test does not report a false failure against wake detection or playback control

### Requirement: Manual UTM wake-word stop validation is diagnosable

The UTM manual validation flow SHALL define an ordered checklist for testing "Hey Jarvis stop" with live ALSA input while playback is active, and SHALL identify the service boundary responsible for a failure.

#### Scenario: Manual live stop failure is classifiable

- **WHEN** the operator starts playback on the UTM VM and says "Hey Jarvis stop" into the configured ALSA capture device
- **THEN** the runbook requires checking wakeword logs for detection, wakeword logs for `/listen` dispatch, orchestrator logs for `/listen source=wakeword`, orchestrator response/tool logs for `playback_control stop`, resolver `/state`, and resolver/mpv process state
- **AND** the observed evidence classifies the failure as wake detection, dispatch, speech understanding, orchestrator playback-control forwarding, resolver stop, or mpv/audio-state cleanup

### Requirement: Wakeword service exposes runtime health indicators
The wakeword service SHALL expose a loopback-only `GET /health` endpoint that reports its current runtime readiness without requiring a wake event. The endpoint SHALL return HTTP 200 when the service process is running, even when one or more dependencies are degraded. The response SHALL include at least `running`, `enabled`, `input_mode`, `model`, `confidence`, `capture_ms`, `capture_device`, `capture_device_visible`, `playback_device_visible`, `orchestrator`, and `last_check` fields. The nested `orchestrator` object SHALL include at least `reachable` and `base_url`. The payload MAY include an optional `reason` field for degraded states.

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

### Requirement: Wakeword health endpoint is loopback-only
The wakeword health endpoint SHALL bind only to root-netns loopback on the target host and SHALL NOT be exposed on the LAN.

#### Scenario: Wakeword health is reachable locally but not from the LAN
- **WHEN** `radiobox-wakeword.service` is active
- **THEN** `GET http://127.0.0.1:<wakeword-health-port>/health` succeeds on the target host
- **AND** the same endpoint is not reachable from another host on the LAN
