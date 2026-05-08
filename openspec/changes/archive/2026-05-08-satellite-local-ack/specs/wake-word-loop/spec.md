## ADDED Requirements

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

#### Scenario: Bake target produces all manifest WAVs from a fresh checkout

- **WHEN** an operator runs the bake target on a host with podman available and no Radiobox services running
- **THEN** the target builds (or reuses) the `tts/Containerfile` builder stage
- **AND** for every phrase id in `sounds/canned/manifest.toml`, produces `sounds/canned/<phrase_id>.wav`
- **AND** every produced WAV is a valid 16-bit PCM file readable by `aplay` and `sounddevice`

#### Scenario: Initial phrase set covers acks, markers, playback verbs, and live-station confirms

- **WHEN** the bake target runs against the initial `sounds/canned/manifest.toml`
- **THEN** WAVs are produced for at minimum: `right_you_are`, `aye_alright`, `will_do`, `searching`, `stopped`, `paused`, `resumed`, `playing_radio_1`, `playing_radio_2`, `playing_radio_3`, `playing_radio_4`, `playing_radio_4_extra`, `playing_radio_5_live`, `playing_radio_5_live_sports_extra`, `playing_radio_6_music`, `playing_asian_network`, `playing_1xtra`

#### Scenario: Satellite container ships the canned phrase set

- **WHEN** the satellite container is built and inspected
- **THEN** `/opt/radiobox/canned/` (or the configured canned-phrase directory) contains every WAV listed in `sounds/canned/manifest.toml`
- **AND** the satellite reads the manifest at startup to build its random-selection set

## MODIFIED Requirements

### Requirement: Wake event triggers a VAD-endpointed capture

On a wake-word detection above the configured confidence threshold, the service SHALL first pause any active audio playback via the orchestrator (in `alsa` mode only), and then capture an utterance window from the live audio stream. The capture window SHALL begin immediately after the wake detection completes (and after the `/listening/start` pause acknowledgement, when in `alsa` mode); there is no audible cue between wake-detect and capture start. Capture SHALL end as soon as one of the following occurs, whichever is first: (a) speech-end is detected by the VAD (continuous trailing silence of at least `RADIOBOX_WAKE_VAD_TAIL_MS` once speech has been observed); or (b) the elapsed capture time reaches the hard cap `RADIOBOX_WAKE_CAPTURE_MS`; or (c) no speech is detected within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start, in which case the service SHALL bail out without dispatching. `RADIOBOX_WAKE_CAPTURE_MS` SHALL default to 4000 ms; `RADIOBOX_WAKE_VAD_TAIL_MS` SHALL default to 300 ms; `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` SHALL default to 1500 ms.

#### Scenario: Wake captures speech and endpoints on trailing silence (alsa mode)

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms after wake detection, with `S < RADIOBOX_WAKE_CAPTURE_MS`
- **THEN** the service POSTs to the orchestrator `/listening/start` with a 500 ms default timeout
- **AND** opens the capture immediately after receiving the pause acknowledgement (or after the timeout) — without playing any pre-capture cue
- **AND** captures audio in `[T_capture_open, T_capture_open + S + RADIOBOX_WAKE_VAD_TAIL_MS]` (approximately, modulo the VAD chunk granularity)
- **AND** dispatches the captured WAV to `/listen` asynchronously
- **AND** plays the satellite-local canned ack in parallel with the dispatch (see "Satellite-local canned ack on speech detected")

#### Scenario: Capture is bounded by the hard cap when speech runs long

- **WHEN** the user keeps speaking past `RADIOBOX_WAKE_CAPTURE_MS` after wake detection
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

### Requirement: Wake-word fixture stop validates active-playback command dispatch

The wake-word fixture test suite SHALL include a fixture-mode check that starts playback, feeds a wake-word stop fixture through `radiobox-wakeword.service`, and verifies that playback stops through the standard `/listen` path. Because fixture mode skips `/listening/start`, this E2E SHALL also include an `alsa`-mode (or live wakeword container) variant that exercises the full pause/dispatch sequence with a satellite-local canned ack and confirms `/unpause` is NOT called after a Stop command.

#### Scenario: Fixture wake stop dispatches and stops playback

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** `radiobox-wakeword.service` is restarted with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing the wake phrase followed by "stop"
- **THEN** wakeword logs report a wake detection above the configured threshold
- **AND** wakeword logs report `dispatch to .../listen ok`
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the orchestrator does NOT call resolver `/unpause` after the stop command

#### Scenario: Live-mode wake stop pauses, captures, plays canned ack, stops, does not unpause

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** the wakeword service is running in `alsa` mode and a wake event is triggered (live mic or injected via ALSA loopback)
- **AND** the captured utterance resolves to `Playback(Stop)`
- **THEN** wakeword logs report calling `/listening/start` and receiving `paused: true`
- **AND** wakeword logs report opening the capture immediately after the pause ack — no pre-capture earcon
- **AND** wakeword logs report playing one canned ack WAV after VAD endpoint
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the orchestrator does NOT call resolver `/unpause` after the stop command

#### Scenario: Missing wake stop fixture is an explicit skip

- **WHEN** the wake-word fixture stop E2E is run
- **AND** the configured wake stop fixture is absent on the guest
- **THEN** the test exits successfully with a `skip:` message naming the missing fixture path
- **AND** the test does not report a false failure against wake detection or playback control

# Note on the retired wake-detect earcon
#
# The earcon was never a standalone Requirement in the canonical spec — its
# semantics lived inside the three Requirements modified above ("Wake event
# triggers a VAD-endpointed capture", "Fixture input mode for CI and laptop
# dev", "Wake-word fixture stop validates active-playback command dispatch").
# The MODIFIED deltas above remove all earcon language from those
# Requirements, which is the spec change. Environment variables
# `RADIOBOX_WAKE_EARCON_PATH` / `RADIOBOX_WAKE_EARCON_DEVICE` become inert and
# are dropped from satellite environment templates. `sounds/wake-*.wav` stays
# in the repository but is no longer played by the wakeword service.
