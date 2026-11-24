# wake-word-loop Specification

## Purpose
TBD - created by archiving change wake-word-mic-loop. Update Purpose after archive.
## Requirements
### Requirement: Continuous mic capture with wake-word detection

The wakeword service SHALL run a continuous audio capture loop against a configured ALSA capture device and SHALL evaluate the captured audio in near real-time with an OpenWakeWord model. While running, the service MUST NOT require any other service to be reachable, and SHALL continue listening across transient orchestrator outages. The capture loop SHALL be resilient to a stalled or faulting capture device: it SHALL read frames with a bounded wait rather than blocking indefinitely, SHALL act on a capture overflow/xrun status indication rather than only logging it, and SHALL tear down and reopen the capture stream to recover the device when frames stop arriving — all without exiting the detect loop or requiring a process restart. Repeated reopen attempts SHALL be rate-limited so a permanently-absent device does not busy-loop.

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

#### Scenario: Capture stall recovers by reopening the stream

- **WHEN** the wakeword service is running in `alsa` mode
- **AND** the capture device stalls so that no frames arrive within the bounded read wait (or a capture overflow/xrun status is raised)
- **THEN** the service tears down and reopens the capture stream against the same configured device
- **AND** resumes feeding the detect loop without the process exiting or being restarted
- **AND** rate-limits reopen attempts when the device remains unavailable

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

The service SHALL support a fixture input mode selected via `RADIOBOX_WAKE_INPUT=fixture`, in which a WAV file path read from `RADIOBOX_WAKE_FIXTURE_PATH` is fed through the same OpenWakeWord pipeline as live ALSA input. In fixture mode, the service SHALL skip the `/listening/start` POST so satellite unit tests remain self-contained without requiring a reachable orchestrator. The speech-end tick AND the deferred speech ack scheduling SHALL still be attempted on speech detected (and tick-playback failure SHALL be logged silently when no audio device is present, per the existing fixture-mode degradation behaviour). The canonical fixture WAV checked into the repository (`sounds/wake-play-radio4.wav`) SHALL be a real human-voice recording — not synthesized speech — so that the verifier's confidence threshold reflects production detection rather than a synthesized-speech accommodation.

#### Scenario: Fixture mode produces a deterministic round-trip

- **WHEN** the service is started with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing a wake word followed by "play Radio 4"
- **THEN** OpenWakeWord detects the wake word in the fixture stream
- **AND** the service captures the post-wake window from the same fixture
- **AND** POSTs the captured WAV to `/listen` with `source=wakeword`

#### Scenario: Fixture mode skips /listening/start and dispatches with tick attempt

- **WHEN** the service is started with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing a wake word followed by "play Radio 4"
- **THEN** OpenWakeWord detects the wake word in the fixture stream
- **AND** the service does NOT POST to `/listening/start`
- **AND** the service does NOT play any pre-capture cue
- **AND** when the VAD endpoints with speech detected, the service attempts to play the tick WAV (succeeds if an output device exists, logs and continues otherwise) AND schedules the deferred speech ack on the standard timer
- **AND** dispatches the fixture WAV to `/listen` with `source=wakeword`

#### Scenario: Fixture mode starts cleanly on a guest with no /dev/snd

- **WHEN** the service runs with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** the host exposes no `/dev/snd` (e.g. Lima vz CI guest)
- **THEN** the service starts and runs the fixture without error
- **AND** the tick playback via `sounddevice` fails silently (no output device) but does not crash the service
- **AND** the deferred-ack scheduling proceeds normally; if the timer fires, the resulting ack playback also fails silently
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

The wake-word fixture test suite SHALL include a fixture-mode check that starts playback, feeds a wake-word stop fixture through `radiobox-wakeword.service`, and verifies that playback stops through the standard `/listen` path. Because fixture mode skips `/listening/start` and skips the boop cue, this E2E SHALL also include an `alsa`-mode (or live wakeword container) variant that exercises the full pause/boop/dispatch sequence with the speech-end tick AND deferred-ack scheduling, and confirms `/unpause` is NOT called after a Stop command.

#### Scenario: Fixture wake stop dispatches and stops playback

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** `radiobox-wakeword.service` is restarted with `RADIOBOX_WAKE_INPUT=fixture` and a fixture WAV containing the wake phrase followed by "stop"
- **THEN** wakeword logs report a wake detection above the configured threshold
- **AND** wakeword logs report `dispatch to .../listen ok`
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the orchestrator does NOT call resolver `/unpause` after the stop command

#### Scenario: Live-mode wake stop pauses, captures, plays tick, defers ack, gets cancelled by canned stop, does not unpause

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** the wakeword service is running in `alsa` mode and a wake event is triggered (live mic or injected via ALSA loopback)
- **AND** the captured utterance resolves to `Playback(Stop)`
- **THEN** wakeword logs report calling `/listening/start` and receiving `paused: true`
- **AND** wakeword logs report opening the capture (`wake.capture_open`) immediately after `/listening/start` resolves, with no audio cue played in between
- **AND** wakeword logs do NOT report playing the boop for this turn (the boop is only the late cue on a first-window no-speech bail)
- **AND** wakeword logs report playing the speech-end tick after VAD endpoint
- **AND** wakeword logs report scheduling the deferred speech ack at `T_end + RADIOBOX_ACK_GRACE_MS`
- **AND** orchestrator logs report `/listen` with `source=wakeword`
- **AND** orchestrator logs report POSTing `/play-canned/stopped` to the satellite
- **AND** wakeword logs report `ack.cancelled_by_result` (the canned stop arrived before the deferred-ack timer fired)
- **AND** wakeword logs do NOT report `ack.fired_deferred` for this turn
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

The wakeword service SHALL expose a loopback-only `GET /health` endpoint that reports its current runtime readiness without requiring a wake event. The endpoint SHALL return HTTP 200 when the service process is running AND its audio capture loop is live, even when one or more dependencies are degraded. The endpoint SHALL return HTTP 503 when the audio capture loop has stalled (see audio-loop liveness below); a stalled capture loop is the service failing its core function and is distinct from a degraded dependency. The response SHALL include at least `running`, `enabled`, `input_mode`, `model`, `confidence`, `capture_ms`, `vad_tail_ms`, `vad_no_speech_ms`, `capture_device`, `capture_device_visible`, `playback_device_visible`, `orchestrator`, `last_check`, `audio_loop_alive`, and `audio_loop_last_tick_ms_ago` fields. The nested `orchestrator` object SHALL include at least `reachable` and `base_url`. The payload MAY include an optional `reason` field for degraded states.

The service SHALL maintain an audio-loop liveness signal as a monotonic timestamp updated on the thread that consumes captured frames, on every detect-loop iteration that consumes a chunk. `audio_loop_alive` SHALL be true when the time since the last tick is at or below a freeze threshold (default 30000 ms, approximately 3× the AEC residual heartbeat cadence) and false otherwise. `audio_loop_last_tick_ms_ago` SHALL report the elapsed time since the last tick in milliseconds. Dependency degradations (orchestrator unreachable, disabled mode, fixture mode on null-audio hosts) SHALL continue to return HTTP 200 and SHALL NOT set `audio_loop_alive` false on their own.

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
- **AND** the response includes `audio_loop_alive=true` and a small `audio_loop_last_tick_ms_ago`

#### Scenario: Stalled audio loop returns HTTP 503

- **WHEN** `radiobox-wakeword.service` is active in `alsa` mode
- **AND** the audio capture loop has not ticked for longer than the freeze threshold (default 30000 ms)
- **THEN** `GET /health` returns HTTP 503
- **AND** the response includes `audio_loop_alive=false`
- **AND** the response includes `audio_loop_last_tick_ms_ago` greater than the freeze threshold
- **AND** the response body remains well-formed JSON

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
- **AND** the response includes `audio_loop_alive=true`
- **AND** the response includes an explanatory `reason` or equivalent degraded diagnostic

### Requirement: Wakeword health endpoint is loopback-only
The wakeword health endpoint SHALL bind only to root-netns loopback on the target host and SHALL NOT be exposed on the LAN.

#### Scenario: Wakeword health is reachable locally but not from the LAN
- **WHEN** `radiobox-wakeword.service` is active
- **THEN** `GET http://127.0.0.1:<wakeword-health-port>/health` succeeds on the target host
- **AND** the same endpoint is not reachable from another host on the LAN

### Requirement: Wake event triggers a VAD-endpointed capture

On a wake-word detection above the configured confidence threshold, the service SHALL POST `/listening/start` to the orchestrator (in `alsa` mode only) and SHALL open the VAD-endpointed capture **immediately** after that POST resolves — whether with a pause acknowledgement, a `paused:false` response, a `chime_ducked:true` response, or a timeout/error. The service SHALL NOT play any audio cue between `/listening/start` resolution and capture-open. The capture stream SHALL be prepended with the contents of the pre-capture preroll ring buffer (see "Pre-capture preroll buffer") starting from `wake_detect_time - RADIOBOX_WAKE_PREROLL_MS`, so the wake phrase itself plus any leading command audio is included in the dispatched WAV. The wake phrase SHALL be stripped from the ASR transcript on the orchestrator before the LLM is invoked (see the `speech-understanding` capability's wake-phrase strip requirement). Capture SHALL end as soon as one of the following occurs, whichever is first: (a) speech-end is detected by the VAD (continuous trailing silence of at least `RADIOBOX_WAKE_VAD_TAIL_MS` once speech has been observed); or (b) the elapsed capture time reaches the hard cap `RADIOBOX_WAKE_CAPTURE_MS`; or (c) no speech is detected within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start, in which case the service SHALL run the no-speech-bail decision tree (see "No-speech bail: late-boop and second capture window"). `RADIOBOX_WAKE_CAPTURE_MS` SHALL default to 4000 ms; `RADIOBOX_WAKE_VAD_TAIL_MS` SHALL default to 300 ms; `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` SHALL default to **500 ms** — short enough to keep the late-boop cue snappy after a wake-word-only utterance, with the second-window VAD ("No-speech bail" requirement) giving the user a generous follow-up window.

Before window 1's live capture loop starts, the service SHALL (when `RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL`, default **true**) feed the preroll slice through the SAME VAD instance the live loop is about to use, with no VAD reset in between ("priming"). This is a root-cause fix for short commands spoken promptly after the wake word, whose speech energy can be mostly or entirely inside the preroll span with only a fast-decaying tail crossing into the live window: the live capture VAD is a stateful, recurrent model, and probing it cold at the exact moment such speech is already mid-decay scores that speech substantially lower than the same audio would score running continuously (as it actually was captured on the hardware microphone). Priming does not alter `vad_endpointed_capture`'s own per-call bookkeeping (speech/silence run counters all still start at zero) — only the underlying model's recurrent state, so a boundary-straddling utterance's post-wake chunks score realistically instead of artificially low. Priming failures SHALL be logged at WARN and swallowed, falling back to today's cold-start behaviour, rather than blocking capture-open.

Additionally, before window 1 opens, the service SHALL check whether the last `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS` (default **96 ms**) of the preroll slice was continuously at or above `RADIOBOX_WAKE_VAD_THRESHOLD` (an independent check, using its own throwaway VAD instance, distinct from the priming above). When true, window 1's capture call SHALL relax `RADIOBOX_WAKE_VAD_MIN_SPEECH_MS` to 0 ("any chunk counts") for that call only, instead of the configured default (200 ms) — the sustained-speech evidence that gate normally requires from the live window was already supplied by the preroll. This mechanism is scoped to window 1 only; the after-boop second window and the no-wake follow-up window (which have no preroll context) are unaffected. `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS=0` disables this relaxation unconditionally.

#### Scenario: Wake captures speech and endpoints on trailing silence (alsa mode)

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms starting at or shortly after T, with `S < RADIOBOX_WAKE_CAPTURE_MS`
- **THEN** the service POSTs to the orchestrator `/listening/start` with a 500 ms default timeout
- **AND** opens the capture immediately after `/listening/start` resolves, with no intervening audio cue
- **AND** the captured WAV is prepended with the preroll ring-buffer segment starting at `T - RADIOBOX_WAKE_PREROLL_MS`
- **AND** the WAV contains the wake phrase followed by the full utterance through `S + RADIOBOX_WAKE_VAD_TAIL_MS` (approximately, modulo VAD chunk granularity)
- **AND** dispatches the captured WAV to `/listen` asynchronously
- **AND** plays the speech-end tick AND schedules the deferred speech ack in parallel with the dispatch (see "Speech-end tick and deferred speech ack")

#### Scenario: One-shot command spoken across the wake word is captured intact

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the user has said "hey jarvis play radio 4" as a single utterance with no pause
- **THEN** the service opens capture immediately after `/listening/start` resolves at time T1
- **AND** the captured WAV prepends preroll audio from `T - RADIOBOX_WAKE_PREROLL_MS` through T1 and continues with the captured stream from T1 onward
- **AND** the dispatched WAV contains both the wake phrase "hey jarvis" and the full "play radio 4" command, with no leading clipping
- **AND** no boop tone is present in the captured WAV
- **AND** the orchestrator's wake-phrase strip (per `speech-understanding`) removes "hey jarvis" from the ASR transcript before LLM invocation

#### Scenario: A short command spoken promptly after the wake word straddling the capture boundary is not lost to a no-speech bail

- **WHEN** OpenWakeWord reports a detection at time T while in `alsa` mode
- **AND** the user says a short imperative ("stop", "resume") immediately after the wake word, such that its speech energy is mostly inside the preroll span and only a brief decaying tail (well under `RADIOBOX_WAKE_VAD_MIN_SPEECH_MS`) crosses into the live capture window
- **AND** the last `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS` of the preroll was continuously at or above `RADIOBOX_WAKE_VAD_THRESHOLD`
- **THEN** the service primes the live capture VAD with the preroll audio before window 1 opens
- **AND** window 1's capture call uses `min_speech_ms=0` instead of the configured `RADIOBOX_WAKE_VAD_MIN_SPEECH_MS`
- **AND** the wake.capture span records `preroll_boundary_speech=true`
- **AND** the utterance registers `speech_seen=true` and is dispatched normally, instead of a no-speech bail

#### Scenario: A wake-word-only utterance whose trailing decay crosses the boundary dispatches, and the orchestrator's boop re-prompts for the command

- **WHEN** OpenWakeWord reports a detection at time T while in `alsa` mode
- **AND** the user says only the wake word ("Jarvis." / "Hey, Jarvis.") with nothing following
- **AND** the wake word's own trailing decay happens to leave the last `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS` of the preroll continuously at or above `RADIOBOX_WAKE_VAD_THRESHOLD`, AND at least one live-window chunk after capture opens also crosses `RADIOBOX_WAKE_VAD_THRESHOLD`
- **THEN** the service is UNABLE to distinguish this case from the boundary-straddling short-command scenario above using amplitude/duration alone (the acoustic signature is the same decaying-speech-across-the-boundary shape) — this is an accepted, deliberate trade-off, not a bug
- **AND** window 1 registers `speech_seen=true` and dispatches the wake-phrase-only WAV to `/listen`, exactly as the short-command case does
- **AND** the orchestrator's ASR transcribes and strips the wake phrase to an empty command, reaching `short_circuit_empty_turn`, which plays exactly one boop via `POST /play-canned/boop`
- **AND** the orchestrator does NOT end the turn there: it holds the listen window (and with it the duck) open and returns `{"stripped_empty": true, "expecting_reprompt": true}`, because that boop means "go ahead, I'm listening" everywhere else in the system and a cue that reports the wrong state is worse than the acoustic ambiguity that caused it (prod turn `b4e891f9`, `.scratch/boop-then-nothing-listens/01`)
- **AND** the satellite opens the after-boop second window on receipt — the SAME window a no-speech window 1 would have opened, with the same `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` patience and the same give-up branch (the spoken "I didn't catch that" plus `/listening/cancel`) — differing only in that it plays no boop of its own, the orchestrator having already played it
- **AND** a command captured in that window is dispatched `source=wakeword` under the ORIGINATING turn's turn_id, epoch and wake confidence, so it routes exactly as the same words would have in one breath
- **AND** the re-prompt is one hop: a command captured in that window which ITSELF strips to nothing does not earn another boop
- **AND** Note: a wake-word-only utterance whose trailing decay does NOT cross the boundary strongly enough to register a live-window chunk (the majority case, e.g. "Jarvis." with a clean tail-off) is UNAFFECTED — it still bails on window 1 and takes the satellite's own boop-then-listen second-window path. Both paths now converge on the same window; the only difference is which side played the cue

#### Scenario: The relaxed min-speech gate and priming are alsa-only; fixture mode is unaffected

- **WHEN** the service is running with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** a fixture WAV is processed, regardless of what audio content happens to be sitting in the preroll ring buffer at wake-detect time
- **THEN** the service does NOT run the preroll-boundary-speech check
- **AND** does NOT prime the live capture VAD from the preroll
- **AND** window 1's capture call uses the configured `RADIOBOX_WAKE_VAD_MIN_SPEECH_MS` unconditionally, exactly as it did before this change

#### Scenario: Capture is bounded by the hard cap when speech runs long

- **WHEN** the user keeps speaking past `RADIOBOX_WAKE_CAPTURE_MS` after capture opens
- **THEN** the service stops capture at `T_capture_open + RADIOBOX_WAKE_CAPTURE_MS`
- **AND** dispatches the captured WAV to `/listen` regardless of whether trailing silence was observed
- **AND** plays the speech-end tick AND schedules the deferred speech ack in parallel with the dispatch (see "Speech-end tick and deferred speech ack")

#### Scenario: No-speech bail-out runs the boop-then-listen decision tree

- **WHEN** the wake word is detected but no speech is observed by the VAD within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start (including after priming and the relaxed-gate check above — the preroll genuinely showed no boundary-adjacent speech, or the live window never crossed threshold even with the relaxed gate)
- **THEN** the service stops the first-window capture without writing or dispatching it directly
- **AND** does NOT play the speech-end tick
- **AND** does NOT schedule the deferred speech ack
- **AND** logs a `wake.no_speech` diagnostic at INFO
- **AND** plays the late-boop cue on the canned-ack ALSA sink, then opens a second VAD-endpointed capture window (see "Late-boop cue and boop-then-listen second window") — or, when the late-boop asset is unavailable in `alsa` mode, POSTs `/listening/cancel` and returns to wake-listening

#### Scenario: Sub-threshold input is ignored

- **WHEN** OpenWakeWord reports activity below the configured confidence threshold
- **THEN** the service does not capture an utterance window
- **AND** does not dispatch to the orchestrator

### Requirement: Canned ack phrase set is reproducibly baked at build time

A canned phrase set SHALL be defined in `sounds/canned/manifest.toml` (phrase id → utterance text), and pre-rendered into committed WAVs at `sounds/canned/<phrase_id>.wav` by a deterministic build-time bake target. The bake target SHALL run the same Piper binary and voice model that is shipped to the runtime TTS container (currently `en_GB-northern_english_male-medium` in `tts/Containerfile`), so baked WAVs and runtime Piper output are voice-consistent. The bake target SHALL run from a fresh checkout with no Pi or running service required, and SHALL be invokable as a single Make target. The satellite container image SHALL include `sounds/canned/` so the WAVs are present on the Pi at startup.

The bake target SHALL skip the `[cues]` section of the manifest. Entries under `[cues]` are non-speech assets (e.g. the late-boop tone, the speech-end tick) that are not Piper-renderable from text; their WAVs are produced by separate dedicated generators (e.g. `scripts/gen-boop.py`, `scripts/gen-tick.py`) and committed alongside the script. Piper-rendering a cue id would overwrite the committed tone asset with TTS output and is forbidden.

#### Scenario: Bake target produces all manifest WAVs from a fresh checkout

- **WHEN** an operator runs the bake target on a host with podman available and no Radiobox services running
- **THEN** the target builds (or reuses) the `tts/Containerfile` builder stage
- **AND** for every phrase id in `sounds/canned/manifest.toml` that is NOT in the `[cues]` section, produces `sounds/canned/<phrase_id>.wav`
- **AND** every produced WAV is a valid 16-bit PCM file readable by `aplay` and `sounddevice`

#### Scenario: Bake target leaves [cues] entries untouched

- **WHEN** an operator runs the bake target against a manifest that contains a `[cues]` section with entries like `boop` and `tick`
- **THEN** the target does NOT invoke Piper for any entry under `[cues]`
- **AND** does NOT overwrite `sounds/canned/boop.wav` or `sounds/canned/tick.wav` or any other committed cue WAV
- **AND** logs (at INFO or DEBUG) that the `[cues]` section was skipped

#### Scenario: Initial phrase set covers acks, markers, playback verbs, live-station confirms, and the tick cue

- **WHEN** the bake target runs against the initial `sounds/canned/manifest.toml`
- **THEN** WAVs are produced for at minimum: `right_you_are`, `aye_alright`, `will_do`, `searching`, `stopped`, `paused`, `resumed`, `playing_radio_1`, `playing_radio_2`, `playing_radio_3`, `playing_radio_4`, `playing_radio_4_extra`, `playing_radio_5_live`, `playing_radio_5_live_sports_extra`, `playing_radio_6_music`, `playing_asian_network`, `playing_1xtra`
- **AND** the `[cues]` section is left untouched so the committed `boop.wav` and `tick.wav` cue WAVs remain present in the image

#### Scenario: Satellite container ships the canned phrase set including the tick cue

- **WHEN** the satellite container is built and inspected
- **THEN** `/opt/radiobox/canned/` (or the configured canned-phrase directory) contains every WAV listed in `sounds/canned/manifest.toml` (including `[cues]` entries such as `boop` and `tick`)
- **AND** the satellite reads the manifest at startup to build its random-selection set for the deferred speech ack and its flat `id → path` lookup for `/play-canned/<id>`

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

### Requirement: Pre-capture preroll buffer includes the wake phrase

The wakeword service SHALL maintain a rolling ring buffer of recent microphone audio of at least `RADIOBOX_WAKE_PREROLL_MS` ms (default **600 ms**, tuned to fit a typical "hey jarvis" wake phrase) at the same sample rate, channel layout, and sample format as the VAD-endpointed capture stream. On wake detection at time T, the service SHALL slice the ring buffer starting at `T - RADIOBOX_WAKE_PREROLL_MS` and continuing through the moment capture opens, and SHALL prepend that slice to the captured WAV before dispatch. The wake phrase ("hey jarvis") therefore SHALL be present in the dispatched WAV. The orchestrator's wake-phrase strip (defined in the `speech-understanding` capability) is responsible for removing the wake portion of the transcript before LLM invocation. If the preroll buffer's oldest sample is later than `T - RADIOBOX_WAKE_PREROLL_MS` (e.g. just-started service), the service SHALL prepend whatever slice is available and log a `wake.preroll_partial` diagnostic at DEBUG. The 600 ms default was chosen after live UTM evidence (2026-05-12) showed the original 1500 ms default pulled substantial pre-pause radio audio into the captured WAV when wake fired during playback; 600 ms still comfortably captures the wake phrase but reduces the radio-bleed window by ~6×. The full radio-bleed fix is gated on hardware AEC (see "AEC reference stream").

#### Scenario: Preroll includes the wake phrase

- **WHEN** OpenWakeWord reports detection at time T while in `alsa` mode
- **AND** the user said "hey jarvis" between T - 500 ms and T (a typical wake-phrase duration)
- **AND** `RADIOBOX_WAKE_PREROLL_MS=600`
- **THEN** the dispatched WAV begins at approximately T - 600 ms
- **AND** contains the full "hey jarvis" wake phrase
- **AND** the orchestrator's wake-phrase strip removes it from the transcript before the LLM is invoked

#### Scenario: Preroll captures barged-in command audio between wake-detect and capture-open

- **WHEN** OpenWakeWord reports detection at time T while in `alsa` mode
- **AND** capture opens at time T + 80 ms (after `/listening/start` resolves)
- **AND** the user has been speaking continuously from before T through after T (e.g. "hey jarvis play radio 4" with no internal pause)
- **THEN** the dispatched WAV contains preroll audio from `T - RADIOBOX_WAKE_PREROLL_MS` through T + 80 ms followed by the VAD-endpointed capture
- **AND** the command audio between T and T + 80 ms is preserved (no leading-syllable clipping)

#### Scenario: Preroll buffer cold start logs partial slice

- **WHEN** the wakeword service has been running for less than `RADIOBOX_WAKE_PREROLL_MS` ms
- **AND** a wake detection fires
- **THEN** the service prepends whatever preroll audio is available (may be less than `RADIOBOX_WAKE_PREROLL_MS` ms)
- **AND** logs a `wake.preroll_partial` diagnostic at DEBUG
- **AND** continues into capture without crashing

### Requirement: Late-boop cue and boop-then-listen second window

When running in `alsa` input mode and the first-window VAD-endpointed capture terminates on a no-speech bail, the wakeword service SHALL play `sounds/canned/boop.wav` once on the canned-ack ALSA sink. Before playing it, if the speaker warm-up (capability `speaker-warmup`) is still in flight at the bail, the service SHALL defer the boop until the gate-open lead-in has elapsed — `min(WARMUP_LEAD_IN_MS, WARMUP_MAX_LEAD_IN_MS)` measured from the warm-up's start, cumulative across superseding wakes (a re-wake that restarts the poke does not reset the clock) — so the cue lands after the amplifier's signal-sense gate has opened rather than being silently swallowed on the first wake after a long idle. Warm turns (warm-up already ended, skipped, or never started) SHALL add no delay, and the second window's no-speech clock SHALL start from when the boop actually plays. The canned-ack sink is the `plug_C50` alias on production hardware, `plug:dmix` on the UTM dev mirror (overridable via `RADIOBOX_ACK_DEVICE`). After the boop the service SHALL re-open a second VAD-endpointed capture window so the user can speak their command in response to the cue. The late-boop is a "go ahead, I'm still listening" prompt — not a "gave up" cue. The second window SHALL use `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` (default **6000 ms**) — substantially more patient than the first window's 500 ms, because the user is explicitly waiting for the boop before speaking. If the second window captures speech, the service SHALL dispatch that capture as a normal `/listen` turn (no preroll prepended — the wake phrase is long past), AND SHALL NOT play the speech-end tick or schedule the deferred speech ack on this branch (the boop already provided the "I'm listening" feedback; a tick on second-window speech-end would be a third cue in a short span). If the second window also no-speeches, the service SHALL play `sounds/canned/i-didnt-catch-that.wav` on the canned-ack ALSA sink (fire-and-forget, non-blocking — the same failure tolerance as the boop: a missing WAV logs WARN once and the bail proceeds without the cue rather than crashing), SHALL log `wake.no_speech_after_boop`, and SHALL return to wake-listening (no second boop, no third window). This is the double no-speech-bail spoken cue: a user who heard the "go ahead" boop and then got nothing is told the box gave up, rather than being left in silence. The boop SHALL NOT play in `fixture` input mode, and the `i-didnt-catch-that` cue is unreachable in `fixture` mode by construction (the second window itself is never opened there). If the boop WAV is missing or playback fails on the device, the service SHALL log a WARN diagnostic and return to listening without crashing. To stop the boop tone polluting the second window's leading edge on hardware that mixes mic + speaker on the same device (e.g. UTM), the service SHALL delay the second window's VAD start by ~250 ms after firing the boop.

The same window SHALL also be entered when the ORCHESTRATOR played the boop: a `/listen` response carrying `expecting_reprompt` (the wake-phrase-only short-circuit — see the `speech-understanding` capability and the wake-word-only scenario above) SHALL open this second window with the boop, and the warm-up gate wait that precedes it, suppressed — the amplifier is demonstrably open, a boop just came out of it. Everything else SHALL be identical: the same `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` patience, the same ~250 ms drain delay, the same tick-free dispatch, and the same give-up branch. The dispatch from a re-prompt window SHALL carry the ORIGINATING turn's turn_id, epoch and wake confidence (it is a continuation of that turn, not a new one) and SHALL NOT arm a further re-prompt window from its own response — one hop, so a user who says nothing but the wake phrase again hears one boop, not a ping-pong. A skill's own clarification window opened from that dispatch is unaffected.

#### Scenario: Boop-then-listen captures the user's follow-up command

- **WHEN** OpenWakeWord fires at time T in `alsa` mode and the user says only "hey jarvis"
- **AND** the first-window VAD bails on no-speech
- **THEN** the service plays `sounds/canned/boop.wav` on the canned-ack sink
- **AND** delays ~250 ms for the boop to drain
- **AND** re-opens VAD-endpointed capture with `no_speech_ms = RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` (default 6000 ms)
- **AND** the user speaks their command within the second window
- **THEN** the service does NOT play the speech-end tick
- **AND** the service does NOT schedule the deferred speech ack
- **AND** dispatches the second-window WAV to `/listen` asynchronously
- **AND** logs `wake.boop_then_listen_dispatch speech_ms=<value>` at INFO

#### Scenario: Cold-turn boop waits for the amplifier gate

- **WHEN** the first wake after a long idle fires the speaker warm-up poke
- **AND** the first-window VAD bails on no-speech while the warm-up is still in flight
- **THEN** the service defers the boop until the gate-open lead-in has elapsed from the warm-up's start
- **AND** the second window's no-speech clock starts from the deferred boop's actual play
- **AND** a superseding re-wake during the poke does not reset the lead-in clock

#### Scenario: Warm-turn boop is not delayed

- **WHEN** a wake fires while the warm-up is already ended, skipped, or not needed
- **AND** the first-window VAD bails on no-speech
- **THEN** the boop plays with no added gate wait

#### Scenario: Second window also times out and the box speaks a double-bail cue

- **WHEN** the second window opens after the boop
- **AND** no speech is observed within `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS`
- **THEN** the service plays `sounds/canned/i-didnt-catch-that.wav` on the canned-ack ALSA sink (fire-and-forget)
- **AND** logs `wake.no_speech_after_boop` at INFO
- **AND** returns to the wake-listening state
- **AND** does NOT play a second boop, does NOT open a third window

#### Scenario: Double-bail cue degrades gracefully when the asset is missing

- **WHEN** the second window also times out with no speech
- **AND** the `i-didnt-catch-that` id is absent from the canned manifest
- **THEN** the service logs a WARN diagnostic once, indicating the missing cue asset
- **AND** returns to the wake-listening state without crashing, without an audible cue

#### Scenario: No late-boop when first-window speech is captured

- **WHEN** the first VAD window captures an utterance with `speech_seen=true`
- **THEN** the service does NOT play the late-boop
- **AND** plays the speech-end tick and schedules the deferred speech ack per "Speech-end tick and deferred speech ack"

#### Scenario: Late-boop suppressed in fixture mode

- **WHEN** the service is running with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** a fixture WAV containing only a wake word (no following speech) is processed
- **THEN** the service does NOT play the late-boop, does NOT open a second window
- **AND** logs the no-speech bail diagnostic as normal

#### Scenario: Missing boop asset degrades gracefully

- **WHEN** capture terminates with no-speech bail in `alsa` mode
- **AND** the `boop` id is absent from the canned manifest
- **THEN** the service logs a WARN diagnostic indicating the missing boop asset
- **AND** returns to the wake-listening state without crashing
- **AND** does NOT open a second capture window (the cue that would have prompted the user is missing)
- **AND** Note: with the preroll-rescue retired (post-AEC), a fast one-shot whose command landed only in the preroll is NOT salvaged in this degraded (boop-absent) state — accepted because a missing boop asset is itself a build/manifest fault, and on a correctly-provisioned host the boop-then-listen second window is the catch.

### Requirement: AEC reference stream includes post-duck playback level

When the wakeword service runs on hardware with hardware AEC available (e.g. ReSpeaker XVF3800), the AEC reference stream provided to the AEC engine during the VAD-endpointed capture window SHALL reflect the **post-duck** playback level on the resolver, not the pre-duck level. This requirement is asserted to constrain hardware-routing work — implementation lives in the hardware-integration change that wires the AEC reference stream.

On the Pi production deployment, the ReSpeaker XVF3800 satisfies this requirement intrinsically: the XMOS DSP's AEC reference is the device's own analog output, and all satellite playback (resolver mpv, Piper TTS, canned ack, voice-timers chime) routes through the XVF3800's USB-Audio playback endpoint and emerges from its 3.5 mm jack into the downstream amplified speaker. Any audio reaching the speaker via a path that bypasses the XVF3800's playback endpoint (e.g. an alternative WiFi or Bluetooth input on the amplified speaker) would not be present in the AEC reference and SHALL NOT be enabled on the production deployment.

#### Scenario: AEC reference matches ducked playback level

- **WHEN** music is playing through the resolver at full volume
- **AND** a wake-word detection fires and `/listening/start` ducks the playback to the configured ducked level
- **AND** the satellite hardware supplies an AEC reference signal to its DSP
- **THEN** the AEC reference signal during the capture window matches the ducked playback level
- **AND** the captured WAV is processed against that reference (residual music is suppressed accordingly)

#### Scenario: Wake stop captured cleanly on XVF3800 with radio at full volume

- **WHEN** the Pi runs the ReSpeaker XVF3800 on its default USB-plug-and-play firmware with playback routed through its 3.5 mm jack into the downstream amplified speaker
- **AND** Radio 4 (or any live BBC stream) is playing through the resolver at full (un-ducked) host volume
- **AND** a user says "hey jarvis stop" within typical near-field distance (≤2 m)
- **THEN** the wakeword service detects the wake at time T
- **AND** the dispatched WAV (preroll-prepended capture per the "Pre-capture preroll buffer" requirement) transcribes via the standard ASR pipeline to "hey jarvis stop" (or a close ASR variant of that command)
- **AND** the transcript does NOT contain words or phrases from the radio content that was playing at time T
- **AND** the orchestrator's wake-phrase strip + playback_control routing executes `stop` against the resolver without confusion from radio-derived tokens

### Requirement: Satellite signals orchestrator when listen window ends without dispatch

Whenever the satellite has POSTed `/listening/start` for a wake event AND the wake-loop decision tree concludes without dispatching `/listen` for that window, the satellite SHALL POST `/listening/cancel` to the orchestrator. This SHALL apply on both no-dispatch paths:

- **After-boop second-window no-speech**: the first VAD window terminates with `speech_seen=false`, the late-boop fires and opens a second window, AND that second window also bails on no-speech (the `wake.no_speech_after_boop` event) — the terminal "we gave up" branch for this wake event.

- **First-window bail with the late-boop suppressed**: when running in `alsa` mode with the late-boop disabled (missing boop asset), the satellite SHALL POST `/listening/cancel` immediately on the first-window no-speech event (there is no second window to await). Fixture mode never POSTs `/listening/start`, so its first-window bail POSTs no cancel.

The POST SHALL be fire-and-forget with a short timeout (e.g. 500 ms). On failure (orchestrator unreachable, timeout, non-2xx response), the satellite SHALL log a WARN diagnostic and continue the wake loop — the orchestrator's watchdog backstop covers this case.

The cancel POST SHALL include the `listen_token` returned by the matching `/listening/start` response, when available, so the orchestrator can match the cancel to its listen-window state.

When the wake-loop decision tree DOES dispatch `/listen` (first-window speech or second-window speech), the satellite SHALL NOT POST `/listening/cancel` — the orchestrator's `/listen` handler is the end-of-listen signal for those branches.

#### Scenario: After-boop no-speech POSTs /listening/cancel

- **WHEN** OpenWakeWord fires at time T in `alsa` mode and the user says only "hey jarvis"
- **AND** the first-window VAD bails on no-speech
- **AND** the late-boop fires and the second window also bails on no-speech
- **AND** the satellite logs `wake.no_speech_after_boop` per the existing late-boop requirement
- **THEN** the satellite POSTs `/listening/cancel` to the orchestrator (fire-and-forget, ≤500 ms timeout)
- **AND** includes the `listen_token` from the matching `/listening/start` response if one was captured
- **AND** returns to the wake-listening state regardless of cancel outcome

#### Scenario: First-window no-speech POSTs cancel when late-boop is suppressed

- **WHEN** the service runs in `alsa` mode and has POSTed `/listening/start` for the wake event
- **AND** the first-window VAD bails on no-speech
- **AND** the late-boop is suppressed because the `boop` asset is missing
- **THEN** the satellite POSTs `/listening/cancel` immediately on the first-window bail
- **AND** does NOT open a second window
- **AND** returns to the wake-listening state
- **AND** in `fixture` mode (which never POSTs `/listening/start` and never plays the boop) a first-window no-speech bail POSTs no cancel and simply returns to the wake-listening state

#### Scenario: Cancel POST failure is logged and ignored

- **WHEN** the satellite POSTs `/listening/cancel`
- **AND** the orchestrator is unreachable, times out, or returns a non-2xx response
- **THEN** the satellite logs a WARN diagnostic (`listening_cancel_failed`)
- **AND** the satellite returns to the wake-listening state without retrying
- **AND** the orchestrator's listen watchdog backstop will eventually release the listen window

#### Scenario: Successful second-window dispatch does NOT trigger /listening/cancel

- **WHEN** the late-boop fires after a first-window bail
- **AND** the second VAD window captures speech and dispatches `/listen`
- **THEN** the satellite SHALL NOT POST `/listening/cancel`
- **AND** the orchestrator's `/listen` handler is the end-of-listen signal for this wake event

### Requirement: Speech-end tick and deferred speech ack

When the VAD-endpointed first-window capture loop terminates with `speech_seen=true` and `no_speech_bailed=false` (i.e. the main wake → speech-end branch), the satellite SHALL:

1. **Play a speech-end tick** — a short non-speech cue from `sounds/canned/tick.wav` on the canned-ack ALSA sink, in a background thread, immediately on speech-end. The tick SHALL be sonically distinct from the wake boop (different pitch contour, envelope, duration) so the user does not confuse them after a wake-then-bail-then-retry sequence. The tick SHALL be ≤120 ms long so it cannot collide audibly with any subsequent result WAV.
2. **Schedule a deferred speech ack** — a randomly-selected WAV from the existing `[acks]` phrase set (`right_you_are`, `aye_alright`, `will_do`) is scheduled to fire on the canned-ack ALSA sink after `RADIOBOX_ACK_GRACE_MS` ms (default **1500 ms**) — IF and only IF no result-bearing dispatch has arrived from the orchestrator before the timer fires.

Both cues SHALL be non-blocking with respect to the `/listen` upload: the dispatch SHALL fire in parallel and SHALL NOT wait for either cue.

The deferred speech ack timer SHALL be **cancelled before firing** by any of the following result-bearing arrivals:

- A POST to `/play-canned/<id>` (orchestrator-driven canned confirmation).
- A POST to `/cancel-ack` (orchestrator-driven Piper-fallback suppression — used when the orchestrator has decided the response will be Piper-rendered prose that does not route through the satellite).

Once the deferred ack has started playing (i.e. the timer fired), it SHALL play to completion. The satellite SHALL NOT stop the ack mid-playback in response to a subsequent result-bearing arrival.

The tick SHALL be suppressed (NOT played) on these branches:

- **`wake.capture_after_boop`** — the late-boop already provided the "I'm listening" feedback for the second capture window, so a tick on the second-window speech-end would be a third cue in a short span.
- **A window-1 dispatch that rests only on the relaxed preroll-boundary gate** — `preroll_boundary_speech` was true AND the live window's own speech fell short of `RADIOBOX_WAKE_VAD_MIN_SPEECH_MS`. That capture may be nothing but the wake word's trailing decay, in which case the turn short-circuits to the orchestrator's boop and the user hears "got your command" followed ~600 ms later by "go ahead" — two cues that contradict each other (observed on the dev VM 2026-07-30). The satellite cannot separate that from a genuine short command at tick time, and per the wake-word-only scenario above it never will on amplitude alone; it does not need to, because the cost of guessing wrong here is one missing cue rather than a lost turn. The satellite SHALL log `wake.tick_held` with the observed and required speech-ms when it holds the tick. The dispatch itself SHALL be unaffected — this rule governs the cue only — and the deferred speech ack SHALL still be scheduled, so a genuine short command with a slow answer is still acknowledged.

The deferred speech ack SHALL be:

- **Suppressed on `wake.capture_after_boop`** with successful second-window dispatch — same rationale as the tick suppression above; the result still plays on success.
- **Suppressed on no-speech bail branches** (`wake.no_speech_bailed`, `wake.no_speech_after_boop`) — no speech was captured, nothing to acknowledge.

Tick playback failure (no audio device, ALSA error, busy sink) SHALL be logged at WARN and SHALL NOT block the dispatch or the deferred-ack scheduling. Deferred-ack playback failure SHALL be logged at WARN and SHALL NOT crash the wake-word loop.

The tick and the deferred ack SHALL share the canned-ack ALSA sink (the `plug_C50` alias by default, overridable via `RADIOBOX_ACK_DEVICE`) — the same sink used today for the existing canned-ack family.

`RADIOBOX_TICK_ENABLED` (default `true`) is a master kill-switch for the tick. `RADIOBOX_TICK_VOLUME_DB` (default `0`) is the dB gain applied at playback time relative to the baked level — positive louder, negative quieter (the baked level is already −3 dB relative to the boop, so positive gain past the baked headroom will clip).

#### Scenario: Tick plays on speech-end and deferred ack is scheduled (alsa mode)

- **WHEN** the wake-word loop detects wake at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms
- **AND** the VAD reports speech-end with `speech_seen=true` at time `T_end = T + S + RADIOBOX_WAKE_VAD_TAIL_MS`
- **THEN** the satellite plays `sounds/canned/tick.wav` through the canned-ack ALSA sink without blocking the dispatch
- **AND** the satellite schedules one of `aye_alright` / `right_you_are` / `will_do` (chosen uniformly at random) to fire at `T_end + RADIOBOX_ACK_GRACE_MS`
- **AND** the satellite dispatches the captured WAV to `/listen` in parallel

#### Scenario: Fast canned result cancels the deferred ack before it fires

- **WHEN** the tick has played and the deferred ack is scheduled at `T_end + 1500 ms`
- **AND** the orchestrator POSTs `/play-canned/playing_radio_4` at `T_end + 600 ms`
- **THEN** the satellite cancels the pending deferred-ack timer before it fires
- **AND** the satellite plays `sounds/canned/playing_radio_4.wav` on the canned-ack ALSA sink
- **AND** no ack WAV (`aye_alright` / `right_you_are` / `will_do`) is played for this turn
- **AND** the satellite logs `ack.cancelled_by_result` at INFO

#### Scenario: Piper-fallback cancel-ack suppresses the deferred ack on dynamic-prose turns

- **WHEN** the tick has played and the deferred ack is scheduled at `T_end + 1500 ms`
- **AND** the orchestrator decides the response is Piper-rendered prose (e.g. waste-collection answer, weather summary) and POSTs `/cancel-ack` at `T_end + 700 ms`
- **THEN** the satellite cancels the pending deferred-ack timer before it fires
- **AND** the satellite returns HTTP 202
- **AND** no ack WAV is played for this turn
- **AND** the Piper-rendered prose (which does NOT route through the satellite) plays on its own audio sink without colliding with an ack

#### Scenario: Slow LLM turn fires the deferred ack, then the result

- **WHEN** the tick has played and the deferred ack is scheduled at `T_end + 1500 ms`
- **AND** no result-bearing dispatch arrives within `RADIOBOX_ACK_GRACE_MS` of `T_end`
- **THEN** the satellite plays the scheduled ack WAV on the canned-ack ALSA sink at `T_end + 1500 ms`
- **AND** the satellite logs `ack.fired_deferred` at INFO
- **AND** when the orchestrator's result-bearing dispatch eventually arrives, the satellite plays the result WAV on the canned-ack ALSA sink without cancelling the ack (the ack has already fired and plays to completion)

#### Scenario: Result arrives after deferred ack has started playing

- **WHEN** the deferred ack has fired and is mid-playback
- **AND** the orchestrator POSTs `/play-canned/<id>` while the ack WAV is still playing
- **THEN** the satellite does NOT stop the ack mid-playback
- **AND** the satellite logs `ack.fired_then_result_inside_window` at INFO (with the elapsed ms since ack-fire) for post-deploy threshold tuning
- **AND** the result WAV plays after the ack completes (sink is serialised within the canned-ack ALSA sink's queue)

#### Scenario: Tick is sonically distinct from the boop

- **WHEN** the satellite is built and the asset `sounds/canned/tick.wav` is committed
- **THEN** the tick WAV duration SHALL be ≤120 ms
- **AND** the tick WAV's dominant pitch contour SHALL be descending (peak frequency at the start, lower at the end)
- **AND** the boop WAV SHALL remain a steady tone of about 880 Hz (unchanged from today; its pitch neither rises nor falls)
- **AND** the tick WAV's centre frequency SHALL differ from the boop WAV's centre frequency by ≥200 Hz
- **AND** the tick WAV's amplitude envelope SHALL be percussive (fast attack, fast decay) — not the sustained sine of the boop

#### Scenario: Tick is suppressed on after-boop second-window dispatch

- **WHEN** the first-window VAD bails on no-speech
- **AND** the late-boop fires and the second window captures speech with `speech_seen=true`
- **THEN** the satellite does NOT play the speech-end tick
- **AND** the satellite does NOT schedule the deferred speech ack
- **AND** the satellite dispatches the second-window WAV to `/listen` as normal

#### Scenario: No cues on no-speech bail branches

- **WHEN** the wake word is detected but the first window bails on no-speech
- **THEN** the satellite SHALL NOT play the speech-end tick on the first-window bail (the late-boop is the cue for this branch)
- **AND** SHALL NOT schedule the deferred speech ack
- **WHEN** the second (after-boop) window also bails on no-speech
- **THEN** the satellite SHALL NOT play any tick or ack
- **AND** the satellite logs `wake.no_speech_after_boop` per the existing late-boop requirement

#### Scenario: Tick playback failure does not block dispatch or ack scheduling

- **WHEN** the satellite attempts to play the tick on speech-end
- **AND** the audio sink is unavailable (no `/dev/snd`, ALSA error, or device busy)
- **THEN** the satellite logs a tick-playback diagnostic at WARN
- **AND** still dispatches the captured WAV to `/listen` normally
- **AND** still schedules the deferred speech ack on the standard timer

#### Scenario: Tick can be disabled by configuration

- **WHEN** the satellite is started with `RADIOBOX_TICK_ENABLED=false`
- **AND** a speech-end event occurs on the main wake-capture branch
- **THEN** the satellite does NOT play the tick
- **AND** the satellite still schedules the deferred speech ack on the standard timer

### Requirement: Satellite exposes a loopback `POST /cancel-ack` endpoint

The satellite's loopback HTTP server (alongside `GET /health`, `POST /chime/start`, `POST /chime/stop`, `POST /play-canned/<id>`) SHALL expose `POST /cancel-ack`. The endpoint SHALL invoke the same `cancel_pending_ack` helper used by `/play-canned/<id>` (with reason `orchestrator_speech`) and SHALL return HTTP 202 unconditionally — including when no deferred ack is currently armed (idempotent no-op). The endpoint SHALL accept an empty body and SHALL ignore any body sent. The endpoint SHALL bind to root-netns loopback only and SHALL NOT be exposed on the LAN, matching the binding scope of `/health` and `/play-canned/<id>`.

When called while the deferred ack timer is armed, the satellite SHALL cancel the timer before it fires, SHALL log `ack.cancelled_by_orchestrator_speech` at INFO, and SHALL return 202. When called while the deferred ack is already mid-playback (timer fired), the satellite SHALL NOT interrupt the ack — the existing "ack plays to completion" rule from "Speech-end tick and deferred speech ack" applies — and SHALL still return 202. When called while no ack is armed (no wake event in flight, or already cancelled), the satellite SHALL return 202 without logging an error.

#### Scenario: Cancel-ack while armed cancels the timer

- **WHEN** the satellite has scheduled a deferred ack at `T_end + RADIOBOX_ACK_GRACE_MS`
- **AND** the orchestrator POSTs `/cancel-ack` at `T_end + 200 ms`
- **THEN** the satellite cancels the pending timer before it fires
- **AND** the satellite returns HTTP 202
- **AND** the satellite logs `ack.cancelled_by_orchestrator_speech` at INFO
- **AND** no ack WAV is played for this turn

#### Scenario: Cancel-ack with no armed timer is a no-op

- **WHEN** no wake event is in flight (no deferred ack armed)
- **AND** the orchestrator POSTs `/cancel-ack`
- **THEN** the satellite returns HTTP 202
- **AND** does not log an error
- **AND** does not affect any subsequent turn

#### Scenario: Cancel-ack while ack is mid-playback does not interrupt

- **WHEN** the deferred ack has fired and is mid-playback
- **AND** the orchestrator POSTs `/cancel-ack`
- **THEN** the satellite does NOT stop the ack mid-playback
- **AND** the satellite returns HTTP 202
- **AND** the ack WAV plays to completion (same semantics as the existing "ack plays to completion" rule)

#### Scenario: Cancel-ack endpoint is loopback-only

- **WHEN** the satellite is running with the loopback HTTP server bound
- **AND** an external host attempts to POST `/cancel-ack` over the LAN
- **THEN** the connection is refused (the endpoint is bound to root-netns loopback only)

### Requirement: AEC residual energy is observable on hardware-AEC hosts

When the wakeword service is configured for a host with on-chip acoustic echo cancellation (`RADIOBOX_WAKE_HARDWARE_AEC=true`), the service SHALL open the ALSA capture device in stereo so the AEC residual channel exposed by the device's production mux is preserved, SHALL feed the AEC-cleaned (left) channel to OpenWakeWord without any change to detection behaviour, and SHALL emit the residual (right) channel energy to journald as a structured metric line at a fixed cadence so an operator can observe AEC effectiveness across playback volumes without running a separate measurement session.

The detection pipeline, the dispatch contract, and the per-frame iterator API consumed by `run_loop` SHALL remain unchanged. The metric is observability-only — it MUST NOT alter capture timing, wake confidence handling, dispatch, or any other behaviour defined elsewhere in this specification.

#### Scenario: Residual RMS is logged continuously during normal operation on a hardware-AEC host

- **WHEN** the wakeword service is started with `RADIOBOX_WAKE_HARDWARE_AEC=true` on a host whose capture device exposes the XVF3800 production mux (L=AEC'd, R=residual)
- **THEN** the service opens the capture device in stereo
- **AND** OpenWakeWord receives the L channel as before (no change to wake confidence or detection latency)
- **AND** journald receives a structured `aec.residual rms_db=<value>` line approximately every 10 seconds
- **AND** the reported `rms_db` value is the dBFS of the rolling R-channel RMS over that window, bounded at a documented floor when the channel is digitally silent

#### Scenario: Non-AEC host keeps mono capture unchanged

- **WHEN** the wakeword service is started with `RADIOBOX_WAKE_HARDWARE_AEC` unset or false (UTM, Lima, fixture mode, or any deployment without on-chip AEC)
- **THEN** the service opens the capture device in mono exactly as it does today
- **AND** no `aec.residual` metric line is emitted
- **AND** the existing wake detection, dispatch, and fixture-mode behaviour are byte-for-byte unchanged

#### Scenario: Residual logging does not perturb wake detection

- **WHEN** a wake word is captured on a hardware-AEC host while residual logging is active
- **THEN** the detection succeeds with the same confidence it would have produced under mono capture for the same L-channel signal
- **AND** the captured utterance window is dispatched to `/listen` under the existing dispatch contract with no additional fields, no additional retries, and no timing change attributable to residual logging

### Requirement: Wakeword container restarts automatically on a stalled audio loop

The wakeword container SHALL be configured to restart itself when its `/health` endpoint reports unhealthy for a sustained interval, without operator intervention. The container's Quadlet unit SHALL define a healthcheck that probes the loopback `/health` endpoint and SHALL cause the container to be restarted after at least two consecutive failing probes. The restart mechanism SHALL be guarded against thrashing so that a persistently-unrecoverable fault (for example, an absent capture device) backs off and surfaces as a failed unit to the runtime health-check command rather than restarting in a tight loop. The configured behaviour SHALL be expressible identically on the Pi and UTM deployment targets using the shared Quadlet template; this capability does not require VPN.

#### Scenario: Sustained unhealthy health triggers a container restart

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the wakeword `/health` endpoint returns HTTP 503 for at least two consecutive healthcheck probes
- **THEN** the wakeword container is restarted by the runtime
- **AND** after restart the audio capture loop resumes and `/health` returns HTTP 200 with `audio_loop_alive=true`

#### Scenario: Healthy service is not restarted

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the wakeword `/health` endpoint returns HTTP 200 on every healthcheck probe
- **THEN** the container is not restarted by the healthcheck

#### Scenario: Persistently unrecoverable fault backs off instead of thrashing

- **WHEN** the wakeword `/health` endpoint remains unhealthy across repeated restarts (for example, the capture device is absent)
- **THEN** the restart mechanism backs off after a bounded burst
- **AND** the unit settles in a failed state observable to the runtime health-check command rather than restarting in a tight loop

### Requirement: Wake capture mints and dispatches a per-turn epoch

On each wake-word detection that proceeds to a dispatch, the system SHALL associate the capture with a monotonic **epoch** that increases per turn. The epoch is the override/liveness token: a higher epoch supersedes a lower one. The orchestrator's `Conversation` entity is the source of truth for the epoch (it is minted at wake-detect and bumped per turn); the satellite mirrors the current active epoch as a single scalar so it can gate playback locally without a round-trip.

Each capture the satellite POSTs to `/listen` SHALL carry its epoch alongside the existing diagnostic fields (`source`, `capture_ms`, `wake_confidence`, `wake_model`). This is additive to the existing dispatch contract — no existing field changes meaning, and no existing branch is removed. The epoch SHALL also join `turn_id` (and `session_id`) on trace spans so a conversation can be followed across turns.

This requirement does not, on its own, introduce the no-wake follow-up window or any cross-turn semantic state; it introduces only the liveness scalar that the single-response guarantee and the queue-flush requirement below depend on.

#### Scenario: Each wake dispatch carries an increasing epoch

- **WHEN** a wake fires and the satellite dispatches a captured WAV to `/listen`
- **THEN** the dispatch includes the current epoch alongside `source=wakeword` and the existing capture metadata
- **AND** a subsequent wake that supersedes this turn carries a strictly greater epoch
- **AND** the epoch appears on the orchestrator's trace spans next to `turn_id`

#### Scenario: Epoch dispatch is additive to the existing contract

- **WHEN** the satellite POSTs a captured WAV to `/listen` with the new epoch field
- **THEN** the existing `source`, `capture_ms`, `wake_confidence`, and `wake_model` fields are present and unchanged
- **AND** the orchestrator's standard voice pipeline runs exactly as it does today for that capture

### Requirement: Satellite gates playback on the active epoch

The satellite SHALL maintain the current active epoch as a single scalar and SHALL use it to gate result-bearing playback (`POST /play-canned/<id>` and the Piper `/speak` path). When a playback request arrives stamped with an epoch older than the satellite's active epoch, the satellite SHALL drop it (no audio) and log a stale-epoch diagnostic. When a new wake supersedes the current turn, the satellite SHALL advance its active epoch and SHALL stop any still-playing superseded result, generalising the existing handle-tracked kill mechanism (today scoped to `_chime_process` / the chime sink) to all result playback.

This gate is the satellite-side enforcement of the `spoken-response` capability's single-response guarantee. Playback whose epoch equals the active epoch SHALL play exactly as today. The gate SHALL be best-effort and non-fatal: a dropped or killed playback SHALL NOT crash the wake loop and SHALL NOT require the orchestrator command to fail.

#### Scenario: Stale-epoch playback request is dropped

- **WHEN** the satellite's active epoch is E2
- **AND** a `POST /play-canned/<id>` arrives stamped with epoch E1 (E1 < E2)
- **THEN** the satellite does not play the WAV
- **AND** logs a stale-epoch drop diagnostic naming both epochs
- **AND** remains available to serve current-epoch playback and `/chime/*` requests

#### Scenario: Superseding wake kills in-flight superseded playback

- **WHEN** a result for epoch E1 is mid-playback on the canned-ack sink
- **AND** a new wake advances the satellite's active epoch to E2
- **THEN** the satellite stops the E1 playback via the generalised handle-tracked kill
- **AND** subsequent E2 playback is unaffected

#### Scenario: Current-epoch playback is unaffected by the gate

- **WHEN** the satellite's active epoch is E
- **AND** a `POST /play-canned/<id>` arrives stamped with epoch E
- **THEN** the satellite plays the WAV exactly as it does today
- **AND** no stale-epoch diagnostic is logged

### Requirement: Capture queue is flushed after dispatch to prevent ghost wakes

Because dispatch occupies the wake loop while a turn is in flight, microphone audio buffered during that turn (for example, an impatient user re-asking) can otherwise be drained afterwards and replay as a spurious wake. After a turn's dispatch completes, the satellite SHALL flush the buffered capture queue (and/or apply a short post-turn cooldown) so that audio accumulated during the in-flight turn is not replayed as a ghost wake against the next listening window. The flush SHALL discard only audio buffered during the just-finished turn; it SHALL NOT prevent the service from detecting a genuinely new wake spoken after the turn completes.

#### Scenario: Buffered retry audio does not replay as a ghost wake

- **WHEN** a turn is dispatched and, while it is in flight, the user re-asks so that retry audio accumulates in the capture queue
- **AND** the turn completes
- **THEN** the satellite flushes the buffered capture queue (and/or applies the post-turn cooldown)
- **AND** the buffered retry audio is not drained into the detector as a second wake
- **AND** a single response (the live turn's) reaches the speaker rather than two overlapping ones

#### Scenario: A genuinely new wake after the turn still triggers

- **WHEN** a turn has completed and the capture queue has been flushed
- **AND** the user speaks a fresh wake phrase after the turn finished
- **THEN** the service detects the new wake normally
- **AND** opens a capture window for it as usual

### Requirement: A wake matching an in-flight resolving turn does not cancel the good answer

To prevent a self-cancelling echo livelock — where buffered echo of the user's own utterance, or a near-identical re-ask, repeatedly supersedes a correct answer that is still being computed — a wake whose utterance matches a turn that is still resolving SHALL coalesce with that in-flight turn rather than superseding it and killing the good answer. The coalesce decision is owned by the orchestrator's `Conversation` entity (it holds the in-flight turn's utterance and status); the satellite continues to dispatch captures normally. Matching MAY be exact or normalised transcript equivalence (the precise equivalence is a design decision recorded in `design.md`).

The "exactly one response reaches the speaker" guarantee for a coalescing re-ask pair holds **absent a further superseding turn**: a subsequent wake carrying a genuinely DIFFERENT utterance is a new intent and SHALL supersede the coalesced answer normally (the user asked for something else; the older answer is correctly gated out). Coalescing only protects an in-flight answer from a re-ask of the SAME utterance, not from a later different command. A coalesce target is also bounded in time — a turn that has sat resolving implausibly long (beyond the slow-path resolution window) is treated as abandoned and is NOT a valid coalesce target, so a re-ask is never dropped forever against a turn that will never answer.

#### Scenario: Re-ask of an in-flight turn coalesces instead of cancelling

- **WHEN** a turn is still resolving (it has not yet produced a result)
- **AND** a new capture arrives whose utterance matches that in-flight turn's utterance
- **THEN** the orchestrator coalesces the new capture with the in-flight turn
- **AND** does not supersede and kill the still-computing good answer
- **AND** exactly one response for that utterance ultimately reaches the speaker

#### Scenario: A different utterance still supersedes

- **WHEN** a turn is in flight (resolving or already answered)
- **AND** a new wake arrives with a different utterance
- **THEN** the new turn supersedes the old one with a greater epoch
- **AND** the prior turn's response is gated out per the satellite epoch-gate requirement

### Requirement: No-wake follow-up capture window

When the orchestrator's response to a dispatch indicates that a follow-up is expected (it carries an "expecting follow-up" signal and a follow-up window **duration**), the satellite SHALL re-arm a VAD-endpointed capture **without** running OpenWakeWord, bounded by the deadline it localizes from that duration. This is a distinct dispatch path through the wake loop, additive to the existing wake-initiated paths: it is entered only on an expecting-follow-up response and only until the deadline.

The satellite SHALL mirror the follow-up signal as local scalars (an `expecting_followup` flag and a `followup_window_ms` duration) pushed down one-way from the orchestrator, localizing its own deadline (`monotonic_now + window_ms`) so the two boxes need not share a clock; it SHALL NOT decide on its own to open a follow-up window. A reply captured in this window SHALL be dispatched to `/listen` with `source=follow_up` and the originating turn's epoch, alongside the existing capture metadata. When the deadline passes with no captured speech, the satellite SHALL report a follow-up timeout and return to ordinary wake-listening.

A capture dispatched as `source=follow_up` SHALL NOT itself re-arm another follow-up window — the no-wake window is one hop only, so the open-mic path cannot chain.

The same one-shot arm carries the OTHER kind of orchestrator-requested window: a response carrying `expecting_reprompt` (no duration — the satellite already owns the after-boop window's patience, so tuning it tunes both entries) SHALL arm a **re-prompt** window instead, driven per "Late-boop cue and boop-then-listen second window". The two kinds SHALL be distinguishable on the arm, since they differ in what they capture and how it is dispatched: a clarification window answers a skill's outstanding question (`source=follow_up`, its own turn id, confidence 0.0), while a re-prompt window captures an ordinary command on the originating turn (`source=wakeword`, that turn's id and wake confidence).

#### Scenario: An expecting-follow-up response re-arms a no-wake capture

- **WHEN** a dispatch's response carries the expecting-follow-up signal and a window duration
- **THEN** the satellite opens a VAD-endpointed capture without running OpenWakeWord
- **AND** a captured reply is dispatched to `/listen` with `source=follow_up` and the originating epoch
- **AND** the existing capture-metadata fields (`capture_ms`, `wake_model`) ride the request as on a wake turn; `wake_confidence` is carried as `0.0` because no wake word fired in this window (the `source=follow_up` field, not the confidence, marks the path)

#### Scenario: No reply before the deadline returns to wake-listening

- **WHEN** the follow-up window is open and the deadline passes with no captured speech
- **THEN** the satellite reports a follow-up timeout
- **AND** returns to ordinary wake-word-gated listening

#### Scenario: A follow-up dispatch does not chain another window

- **WHEN** a capture is dispatched as `source=follow_up`
- **THEN** the satellite does not re-arm a second no-wake window off that dispatch
- **AND** returns to ordinary wake-word-gated listening regardless of the response


### Requirement: A household-trained verifier rejects false fires before a turn starts
When `RADIOBOX_WAKE_VERIFIER_PATH` names a weights file, the satellite SHALL score every fire that passes the confidence/patience gate with a second-stage verifier over the detector's own 16-embedding window at the fire instant, before any cue, capture or dispatch. In `enforce` mode (`RADIOBOX_WAKE_VERIFIER_MODE`, the default) a fire scoring below `RADIOBOX_WAKE_VERIFIER_THRESHOLD` SHALL NOT start a turn, but SHALL still be recorded: a `wake.verifier_rejected` span carrying `wake_confidence`, `verifier_score` and `verifier_threshold`, and a wake-clip holding the pre-detection audio, under its own turn_id, so a real wake lost to the verifier is measurable. An accepted fire SHALL carry `verifier_score` on its `wake.capture` span. An empty path, or a weights file that cannot be loaded, SHALL leave wake detection exactly as it is without the verifier, never stop it.

#### Scenario: TV speech that fires the detector is rejected silently
- **WHEN** the detector fires at or above the confidence gate on speech the verifier scores below the threshold
- **THEN** no boop, tick, `/listening/start`, capture or `/listen` dispatch happens
- **AND** one `wake.verifier_rejected` span and one wake-clip (preroll only) are emitted under a fresh turn_id
- **AND** the detector is reset so the tail of the same speech cannot re-fire

#### Scenario: A real wake proceeds and records its verifier score
- **WHEN** the verifier scores the fire at or above the threshold
- **THEN** the wake turn runs unchanged and its `wake.capture` span carries `verifier_score` (4 dp) beside `wake_confidence`

#### Scenario: Shadow mode records without rejecting
- **WHEN** `RADIOBOX_WAKE_VERIFIER_MODE=shadow`
- **THEN** every fire runs its normal turn and `wake.capture` carries `verifier_score`, whatever the score

#### Scenario: Verifier off or unloadable leaves detection unchanged
- **WHEN** `RADIOBOX_WAKE_VERIFIER_PATH` is empty, missing or unreadable
- **THEN** wake turns run exactly as without the feature, with no `verifier_score` attribute, and an unreadable file is logged once at startup
