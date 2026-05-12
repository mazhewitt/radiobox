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

The service SHALL support a fixture input mode selected via `RADIOBOX_WAKE_INPUT=fixture`, in which a WAV file path read from `RADIOBOX_WAKE_FIXTURE_PATH` is fed through the same OpenWakeWord pipeline as live ALSA input. In fixture mode, the service SHALL skip the `/listening/start` POST so satellite unit tests remain self-contained without requiring a reachable orchestrator. The satellite-local canned ack SHALL still be attempted on speech detected (and failure SHALL be logged silently when no audio device is present). The canonical fixture WAV checked into the repository (`sounds/wake-play-radio4.wav`) SHALL be a real human-voice recording — not synthesized speech — so that the verifier's confidence threshold reflects production detection rather than a synthesized-speech accommodation.

#### Scenario: Fixture mode produces a deterministic round-trip

- **WHEN** the service is started with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing a wake word followed by "play Radio 4"
- **THEN** OpenWakeWord detects the wake word in the fixture stream
- **AND** the service captures the post-wake window from the same fixture
- **AND** POSTs the captured WAV to `/listen` with `source=wakeword`

#### Scenario: Fixture mode skips /listening/start and dispatches with canned-ack attempt

- **WHEN** the service is started with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing a wake word followed by "play Radio 4"
- **THEN** OpenWakeWord detects the wake word in the fixture stream
- **AND** the service does NOT POST to `/listening/start`
- **AND** the service does NOT play any pre-capture cue
- **AND** when the VAD endpoints with speech detected, the service attempts to play one canned ack WAV (succeeds if an output device exists, logs and continues otherwise)
- **AND** dispatches the fixture WAV to `/listen` with `source=wakeword`

#### Scenario: Fixture mode starts cleanly on a guest with no /dev/snd

- **WHEN** the service runs with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** the host exposes no `/dev/snd` (e.g. Lima vz CI guest)
- **THEN** the service starts and runs the fixture without error
- **AND** the canned-ack playback via `sounddevice` fails silently (no output device) but does not crash the service
- **AND** the wakeword container does not require any audio device passthrough to function

#### Scenario: Fixture mode does not require a mic device

- **WHEN** the service runs with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** no ALSA capture device is available on the host
- **THEN** the service runs the fixture WAV through the OpenWakeWord pipeline
- **AND** dispatches the captured WAV to `/listen` without opening any capture device

### Requirement: CLI WAV-file entrypoint is preserved

The orchestrator CLI `radiobox listen <wav>` entrypoint SHALL remain available alongside the live wake-word loop, so developers can drive the voice pipeline without a mic or wake-word service.

#### Scenario: WAV-file CLI works with wakeword service running

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the operator runs `radiobox listen sounds/play-radio-4.wav`
- **THEN** the CLI POSTs to `/listen` with `source=cli` and runs the full pipeline
- **AND** the wakeword service is unaffected

### Requirement: Wake-word fixture stop validates active-playback command dispatch

The wake-word fixture test suite SHALL include a fixture-mode check that starts playback, feeds a wake-word stop fixture through `radiobox-wakeword.service`, and verifies that playback stops through the standard `/listen` path. Because fixture mode skips `/listening/start` and skips the boop cue, this E2E SHALL also include an `alsa`-mode (or live wakeword container) variant that exercises the full pause/boop/dispatch sequence with a satellite-local canned ack and confirms `/unpause` is NOT called after a Stop command.

#### Scenario: Fixture wake stop dispatches and stops playback

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** `radiobox-wakeword.service` is restarted with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing the wake phrase followed by "stop"
- **THEN** wakeword logs report a wake detection above the configured threshold
- **AND** wakeword logs report `dispatch to .../listen ok`
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the orchestrator does NOT call resolver `/unpause` after the stop command

#### Scenario: Live-mode wake stop pauses, plays boop, captures, plays canned ack, stops, does not unpause

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** the wakeword service is running in `alsa` mode and a wake event is triggered (live mic or injected via ALSA loopback)
- **AND** the captured utterance resolves to `Playback(Stop)`
- **THEN** wakeword logs report calling `/listening/start` and receiving `paused: true`
- **AND** wakeword logs report playing the pre-capture boop cue before opening capture
- **AND** wakeword logs report opening the capture immediately after the boop returns
- **AND** wakeword logs report playing one canned ack WAV after VAD endpoint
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

### Requirement: Wakeword health endpoint is loopback-only
The wakeword health endpoint SHALL bind only to root-netns loopback on the target host and SHALL NOT be exposed on the LAN.

#### Scenario: Wakeword health is reachable locally but not from the LAN
- **WHEN** `radiobox-wakeword.service` is active
- **THEN** `GET http://127.0.0.1:<wakeword-health-port>/health` succeeds on the target host
- **AND** the same endpoint is not reachable from another host on the LAN

### Requirement: Wake event triggers a VAD-endpointed capture

On a wake-word detection above the configured confidence threshold, the service SHALL first pause any active audio playback via the orchestrator (in `alsa` mode only), then play a short pre-capture boop cue (in `alsa` mode only — see "Pre-capture boop cue in alsa mode"), and then capture an utterance window from the live audio stream. The capture window SHALL begin immediately after the boop cue playback returns (in `alsa` mode) or immediately after the wake detection (in `fixture` mode). Capture SHALL end as soon as one of the following occurs, whichever is first: (a) speech-end is detected by the VAD (continuous trailing silence of at least `RADIOBOX_WAKE_VAD_TAIL_MS` once speech has been observed); or (b) the elapsed capture time reaches the hard cap `RADIOBOX_WAKE_CAPTURE_MS`; or (c) no speech is detected within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start, in which case the service SHALL bail out without dispatching. `RADIOBOX_WAKE_CAPTURE_MS` SHALL default to 4000 ms; `RADIOBOX_WAKE_VAD_TAIL_MS` SHALL default to 300 ms; `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` SHALL default to 1500 ms.

#### Scenario: Wake captures speech and endpoints on trailing silence (alsa mode)

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms after the boop cue completes, with `S < RADIOBOX_WAKE_CAPTURE_MS`
- **THEN** the service POSTs to the orchestrator `/listening/start` with a 500 ms default timeout
- **AND** plays the pre-capture boop cue synchronously
- **AND** opens the capture immediately after the boop returns
- **AND** captures audio in `[T_capture_open, T_capture_open + S + RADIOBOX_WAKE_VAD_TAIL_MS]` (approximately, modulo the VAD chunk granularity)
- **AND** dispatches the captured WAV to `/listen` asynchronously
- **AND** plays the satellite-local canned ack in parallel with the dispatch (see "Satellite-local canned ack on speech detected")

#### Scenario: Capture is bounded by the hard cap when speech runs long

- **WHEN** the user keeps speaking past `RADIOBOX_WAKE_CAPTURE_MS` after the boop cue completes
- **THEN** the service stops capture at `T_capture_open + RADIOBOX_WAKE_CAPTURE_MS`
- **AND** dispatches the captured WAV to `/listen` regardless of whether trailing silence was observed
- **AND** plays the satellite-local canned ack in parallel with the dispatch

#### Scenario: No-speech bail-out when wake fires without an utterance

- **WHEN** the wake word is detected but no speech is observed by the VAD within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start
- **THEN** the service stops capture without writing or dispatching a WAV
- **AND** does NOT play the satellite-local canned ack
- **AND** logs a `wake.no_speech` diagnostic at INFO
- **AND** returns to the listening state

#### Scenario: Sub-threshold input is ignored

- **WHEN** OpenWakeWord reports activity below the configured confidence threshold
- **THEN** the service does not capture an utterance window
- **AND** does not dispatch to the orchestrator

### Requirement: Satellite-local canned ack on speech detected

When the VAD-endpointed capture loop terminates with `speech_seen=true` and `no_speech_bailed=false`, the satellite SHALL play a randomly-selected canned ack WAV from a phrase set baked into its container image (`/opt/radiobox/canned/`). The ack SHALL play through the same ALSA sink used for any other satellite-local playback (the `plug_C50` alias by default, overridable via `RADIOBOX_ACK_DEVICE`). The ack playback SHALL be non-blocking with respect to the `/listen` upload: the dispatch SHALL fire in parallel and SHALL NOT wait for ack playback completion. The ack SHALL NOT play when the capture bails on no-speech.

#### Scenario: Ack plays as soon as VAD endpoints (alsa mode)

- **WHEN** the wake-word loop detects wake at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms
- **AND** the VAD reports speech-end with `speech_seen=true` at time `T + S + RADIOBOX_WAKE_VAD_TAIL_MS`
- **THEN** the satellite picks one canned ack WAV uniformly at random from the baked ack set
- **AND** plays it through the satellite ALSA sink without blocking the dispatch
- **AND** dispatches the captured WAV to `/listen` in parallel with ack playback

#### Scenario: No ack on no-speech bail-out

- **WHEN** the wake word is detected but no speech is observed within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS`
- **THEN** the satellite SHALL NOT play a canned ack
- **AND** SHALL NOT dispatch a WAV to `/listen`

#### Scenario: Ack playback failure does not block dispatch

- **WHEN** the satellite plays the canned ack
- **AND** the audio sink is unavailable (no `/dev/snd`, ALSA error, or device busy)
- **THEN** the satellite logs an ack-playback diagnostic at WARN
- **AND** still dispatches the captured WAV to `/listen` normally

### Requirement: Canned ack phrase set is reproducibly baked at build time

A canned phrase set SHALL be defined in `sounds/canned/manifest.toml` (phrase id → utterance text), and pre-rendered into committed WAVs at `sounds/canned/<phrase_id>.wav` by a deterministic build-time bake target. The bake target SHALL run the same Piper binary and voice model that is shipped to the runtime TTS container (currently `en_GB-northern_english_male-medium` in `tts/Containerfile`), so baked WAVs and runtime Piper output are voice-consistent. The bake target SHALL run from a fresh checkout with no Pi or running service required, and SHALL be invokable as a single Make target. The satellite container image SHALL include `sounds/canned/` so the WAVs are present on the Pi at startup.

The bake target SHALL skip the `[cues]` section of the manifest. Entries under `[cues]` are non-speech assets (e.g. the pre-capture boop tone) that are not Piper-renderable from text; their WAVs are produced by separate dedicated generators (e.g. `scripts/gen-boop.py`) and committed alongside the script. Piper-rendering a cue id would overwrite the committed tone asset with TTS output and is forbidden.

#### Scenario: Bake target produces all manifest WAVs from a fresh checkout

- **WHEN** an operator runs the bake target on a host with podman available and no Radiobox services running
- **THEN** the target builds (or reuses) the `tts/Containerfile` builder stage
- **AND** for every phrase id in `sounds/canned/manifest.toml` that is NOT in the `[cues]` section, produces `sounds/canned/<phrase_id>.wav`
- **AND** every produced WAV is a valid 16-bit PCM file readable by `aplay` and `sounddevice`

#### Scenario: Bake target leaves [cues] entries untouched

- **WHEN** an operator runs the bake target against a manifest that contains a `[cues]` section with entries like `boop`
- **THEN** the target does NOT invoke Piper for any entry under `[cues]`
- **AND** does NOT overwrite `sounds/canned/boop.wav` or other cue WAVs
- **AND** logs (at INFO or DEBUG) that the `[cues]` section was skipped

#### Scenario: Initial phrase set covers acks, markers, playback verbs, and live-station confirms

- **WHEN** the bake target runs against the initial `sounds/canned/manifest.toml`
- **THEN** WAVs are produced for at minimum: `right_you_are`, `aye_alright`, `will_do`, `searching`, `stopped`, `paused`, `resumed`, `playing_radio_1`, `playing_radio_2`, `playing_radio_3`, `playing_radio_4`, `playing_radio_4_extra`, `playing_radio_5_live`, `playing_radio_5_live_sports_extra`, `playing_radio_6_music`, `playing_asian_network`, `playing_1xtra`

#### Scenario: Satellite container ships the canned phrase set

- **WHEN** the satellite container is built and inspected
- **THEN** `/opt/radiobox/canned/` (or the configured canned-phrase directory) contains every WAV listed in `sounds/canned/manifest.toml` (including `[cues]` entries such as `boop`)
- **AND** the satellite reads the manifest at startup to build its random-selection set and its flat `id → path` lookup

### Requirement: Satellite exposes a fire-and-forget canned-WAV endpoint

The satellite's loopback HTTP server (alongside `GET /health`, `POST /chime/start`, `POST /chime/stop`) SHALL expose `POST /play-canned/<id>`. The endpoint SHALL look up `<id>` against the loaded `sounds/canned/manifest.toml` (the same manifest used by the wake-detect canned ack), dispatch playback of the corresponding WAV to the canned-ack ALSA sink (`sounddevice` backend on the same alias used today by `play_canned_ack`), and return a response immediately without waiting for the WAV to finish.

The endpoint SHALL behave as follows:
- 202 Accepted with `{"id": "<id>", "dispatched": true}` when the id is known and playback was successfully dispatched (background thread spawned).
- 404 Not Found with `{"error": "unknown_canned_id", "id": "<id>"}` when the id is not present in the manifest.
- 503 Service Unavailable with `{"error": "manifest_empty"}` when the manifest is empty or could not be loaded at startup (e.g. baked WAVs missing in the image).
- The request body SHALL be empty; the id SHALL be the URL path segment.

The endpoint SHALL be safe to call concurrently with `/chime/start` and `/chime/stop`. It SHALL NOT interfere with an in-flight chime, and `/chime/stop` SHALL NOT interrupt a canned-WAV play (canned acks are short and fire-and-forget). The canned-WAV ALSA sink and the chime ALSA sink remain independent (per the existing three-sink layout: canned-ack / piper / resolver mpv).

The endpoint SHALL be loopback-only (`127.0.0.1`) like the other satellite endpoints, and SHALL be reachable from the orchestrator container via the existing `RADIOBOX_SATELLITE_URL` configuration.

#### Scenario: Known canned id is dispatched and returns immediately

- **WHEN** the orchestrator POSTs to the satellite's `/play-canned/playing_radio_4`
- **AND** the manifest contains `playing_radio_4 = "Playing Radio 4."`
- **AND** the corresponding `sounds/canned/playing_radio_4.wav` exists in the satellite image
- **THEN** the satellite returns 202 with `{"id": "playing_radio_4", "dispatched": true}` within 50 ms
- **AND** the canned WAV begins playing on the canned-ack ALSA sink in a background thread
- **AND** the satellite remains available to serve further `/play-canned/<id>` and `/chime/*` requests while the WAV is playing

#### Scenario: Unknown canned id returns 404

- **WHEN** the orchestrator POSTs to the satellite's `/play-canned/playing_radio_99`
- **AND** the manifest does not contain `playing_radio_99`
- **THEN** the satellite returns 404 with `{"error": "unknown_canned_id", "id": "playing_radio_99"}`
- **AND** no audio is played
- **AND** no error is logged at WARN or above (404 on canned id is an expected fallback signal)

#### Scenario: Empty manifest returns 503

- **WHEN** the satellite is started against a manifest that fails to load (file missing or empty)
- **AND** the orchestrator POSTs to `/play-canned/<any_id>`
- **THEN** the satellite returns 503 with `{"error": "manifest_empty"}`
- **AND** the satellite logs the manifest-load failure at startup at WARN

#### Scenario: Canned playback runs concurrently with an in-flight chime

- **WHEN** a chime is currently playing via `/chime/start`
- **AND** the orchestrator POSTs to `/play-canned/stopped` to confirm a stop
- **THEN** the satellite returns 202 immediately
- **AND** the canned WAV plays on the canned-ack sink without interrupting the chime on its own sink
- **AND** `/chime/stop` (if subsequently called) interrupts only the chime, not the canned-WAV play

### Requirement: Pre-capture boop cue in alsa mode

When running in `alsa` input mode, the wakeword service SHALL play a short non-speech audio cue (the "boop") immediately after the `/listening/start` POST resolves (either with a pause acknowledgement or with a timeout/error) and immediately before opening the VAD-endpointed capture. The boop SHALL be played synchronously via the same satellite-local canned-ack ALSA sink used for the post-capture canned ack (the `plug_C50` alias by default, overridable via `RADIOBOX_ACK_DEVICE`). Capture SHALL NOT begin until boop playback has fully drained the device buffer, so the boop never bleeds into the captured WAV.

The boop SHALL be a non-Piper-rendered sine pip asset committed at `sounds/canned/boop.wav` and registered in `sounds/canned/manifest.toml` under a top-level `[cues]` section. The asset SHALL be reproducible from a committed generator script (`scripts/gen-boop.py`) so the parameters (frequency, duration, fade envelope) are auditable and tweakable from source.

The boop cue SHALL be unconditional in `alsa` mode — there SHALL be no env flag to disable it. The cue is unconditional regardless of whether `/listening/start` returned successfully, so the user receives the same audible signal whether or not the orchestrator was reachable to perform the duck.

If the boop WAV is missing from the satellite image or playback fails on the device, the service SHALL log the failure as a diagnostic at WARN and proceed into capture without crashing.

#### Scenario: Boop plays between /listening/start and capture in alsa mode

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the `/listening/start` POST resolves at time T1
- **THEN** the service plays `sounds/canned/boop.wav` synchronously through the canned-ack ALSA sink
- **AND** the service does NOT open the VAD-endpointed capture until boop playback returns
- **AND** the captured WAV does not contain the boop tone

#### Scenario: Boop plays even when /listening/start times out or fails

- **WHEN** OpenWakeWord reports a detection above threshold while running in `alsa` input mode
- **AND** the `/listening/start` POST fails (orchestrator unreachable, 5xx, or timeout)
- **THEN** the service logs the listening/start failure as a diagnostic
- **AND** still plays the boop cue before opening capture
- **AND** continues into the VAD-endpointed capture as normal

#### Scenario: Missing boop asset degrades gracefully

- **WHEN** the wakeword service starts and `sounds/canned/boop.wav` is absent from the canned directory
- **AND** OpenWakeWord reports a detection above threshold in `alsa` mode
- **THEN** the service logs a WARN diagnostic indicating the missing boop asset
- **AND** opens the VAD-endpointed capture immediately (no cue, but no crash)
- **AND** the rest of the dispatch pipeline (canned ack, /listen) is unaffected

#### Scenario: Boop is reproducible from the committed generator script

- **WHEN** an operator runs `python3 scripts/gen-boop.py` on a host with numpy available
- **THEN** the script writes a deterministic 16-bit mono PCM WAV to `sounds/canned/boop.wav`
- **AND** the resulting WAV is a valid audio file readable by `aplay` and `sounddevice`
- **AND** the WAV duration is approximately 150 ms

#### Scenario: Boop sink is the canned-ack sink, not the resolver or piper sink

- **WHEN** the boop is played on the Pi where the three audio sinks (canned-ack, piper, resolver mpv) are routed to distinct ALSA devices
- **THEN** the boop emerges from the canned-ack sink (the `plug_C50` alias or the `RADIOBOX_ACK_DEVICE` override)
- **AND** does NOT fall back to HDMI
- **AND** does NOT interfere with an in-flight resolver mpv playback or piper TTS

