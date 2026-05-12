## ADDED Requirements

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

## MODIFIED Requirements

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
