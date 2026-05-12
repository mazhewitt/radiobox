## MODIFIED Requirements

### Requirement: Wake event triggers a VAD-endpointed capture

On a wake-word detection above the configured confidence threshold, the service SHALL POST `/listening/start` to the orchestrator (in `alsa` mode only) and SHALL open the VAD-endpointed capture **immediately** after that POST resolves — whether with a pause acknowledgement, a `paused:false` response, a `chime_ducked:true` response, or a timeout/error. The service SHALL NOT play any audio cue between `/listening/start` resolution and capture-open. The capture stream SHALL be prepended with the contents of the pre-capture preroll ring buffer (see "Pre-capture preroll buffer") starting from `wake_detect_time - RADIOBOX_WAKE_PREROLL_MS`, so the wake phrase itself plus any leading command audio is included in the dispatched WAV. The wake phrase SHALL be stripped from the ASR transcript on the orchestrator before the LLM is invoked (see the `speech-understanding` capability's wake-phrase strip requirement). Capture SHALL end as soon as one of the following occurs, whichever is first: (a) speech-end is detected by the VAD (continuous trailing silence of at least `RADIOBOX_WAKE_VAD_TAIL_MS` once speech has been observed); or (b) the elapsed capture time reaches the hard cap `RADIOBOX_WAKE_CAPTURE_MS`; or (c) no speech is detected within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start, in which case the service SHALL run the no-speech-bail decision tree (see "No-speech bail: preroll-rescue, late-boop, and second capture window"). `RADIOBOX_WAKE_CAPTURE_MS` SHALL default to 4000 ms; `RADIOBOX_WAKE_VAD_TAIL_MS` SHALL default to 300 ms; `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` SHALL default to **500 ms** — short enough to keep the late-boop cue snappy after a wake-word-only utterance, with the second-window VAD ("No-speech bail" requirement) giving the user a generous follow-up window.

#### Scenario: Wake captures speech and endpoints on trailing silence (alsa mode)

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the user speaks an utterance lasting `S` ms starting at or shortly after T, with `S < RADIOBOX_WAKE_CAPTURE_MS`
- **THEN** the service POSTs to the orchestrator `/listening/start` with a 500 ms default timeout
- **AND** opens the capture immediately after `/listening/start` resolves, with no intervening audio cue
- **AND** the captured WAV is prepended with the preroll ring-buffer segment starting at `T - RADIOBOX_WAKE_PREROLL_MS`
- **AND** the WAV contains the wake phrase followed by the full utterance through `S + RADIOBOX_WAKE_VAD_TAIL_MS` (approximately, modulo VAD chunk granularity)
- **AND** dispatches the captured WAV to `/listen` asynchronously
- **AND** plays the satellite-local post-capture canned ack in parallel with the dispatch (see "Satellite-local canned ack on speech detected")

#### Scenario: One-shot command spoken across the wake word is captured intact

- **WHEN** OpenWakeWord reports a detection above threshold at time T while running in `alsa` input mode
- **AND** the user has said "hey jarvis play radio 4" as a single utterance with no pause
- **THEN** the service opens capture immediately after `/listening/start` resolves at time T1
- **AND** the captured WAV prepends preroll audio from `T - RADIOBOX_WAKE_PREROLL_MS` through T1 and continues with the captured stream from T1 onward
- **AND** the dispatched WAV contains both the wake phrase "hey jarvis" and the full "play radio 4" command, with no leading clipping
- **AND** no boop tone is present in the captured WAV
- **AND** the orchestrator's wake-phrase strip (per `speech-understanding`) removes "hey jarvis" from the ASR transcript before LLM invocation

#### Scenario: Capture is bounded by the hard cap when speech runs long

- **WHEN** the user keeps speaking past `RADIOBOX_WAKE_CAPTURE_MS` after capture opens
- **THEN** the service stops capture at `T_capture_open + RADIOBOX_WAKE_CAPTURE_MS`
- **AND** dispatches the captured WAV to `/listen` regardless of whether trailing silence was observed
- **AND** plays the satellite-local post-capture canned ack in parallel with the dispatch

#### Scenario: No-speech bail-out runs the rescue / boop-then-listen decision tree

- **WHEN** the wake word is detected but no speech is observed by the VAD within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start
- **THEN** the service stops the first-window capture without writing or dispatching it directly
- **AND** does NOT play the satellite-local post-capture canned ack
- **AND** logs a `wake.no_speech` diagnostic at INFO
- **AND** evaluates the preroll-rescue gate (see "Preroll-rescue for short one-shot commands") — if the preroll holds a substantial utterance (typically `≥ RADIOBOX_WAKE_PREROLL_DISPATCH_SPEECH_MS` of voiced speech) AND nothing was playing at wake-detect time, the service dispatches the preroll-only WAV and skips the late-boop
- **AND** otherwise plays the late-boop cue on the canned-ack ALSA sink, then opens a second VAD-endpointed capture window (see "Late-boop cue and boop-then-listen second window")

#### Scenario: Sub-threshold input is ignored

- **WHEN** OpenWakeWord reports activity below the configured confidence threshold
- **THEN** the service does not capture an utterance window
- **AND** does not dispatch to the orchestrator

## ADDED Requirements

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

### Requirement: Preroll-rescue for short one-shot commands

When running in `alsa` input mode, the first-window VAD-endpointed capture terminates on no-speech bail, AND the orchestrator's `/listening/start` response indicates nothing was playing (neither `paused:true` nor `chime_ducked:true`), the wakeword service SHALL run an offline silero VAD pass over the preroll-buffer slice and count voiced-speech chunks. If the preroll holds at least `RADIOBOX_WAKE_PREROLL_DISPATCH_SPEECH_MS` (default **600 ms**) of voiced speech, the service SHALL treat the preroll as a one-shot dispatch: play the satellite-local post-capture canned ack and dispatch the preroll-only WAV to `/listen` asynchronously, then return to the wake-listening state. The service SHALL NOT play the late-boop on this branch. This rescue path catches the case where OpenWakeWord fires LATE relative to a short command like "hey jarvis stop" — the entire command lives in the preroll while the live capture sees only post-command silence.

The rescue path SHALL be suppressed when the orchestrator reported something was playing. The preroll under playback is full of resolver/chime audio, not the user's command; the offline VAD would fire on voiceovers and dispatch nonsense (UTM evidence, 2026-05-12). Under playback, the no-speech-bail decision falls through to the boop-then-listen second window instead.

#### Scenario: One-shot "hey jarvis stop" rescues via preroll dispatch

- **WHEN** OpenWakeWord fires at time T in `alsa` mode after a fast "hey jarvis stop" utterance
- **AND** capture-open at T+ε sees only trailing silence (the "stop" already finished in the preroll)
- **AND** the first window bails on no-speech within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS`
- **AND** the `/listening/start` response showed no audio was playing
- **AND** offline VAD over the preroll reports ≥ `RADIOBOX_WAKE_PREROLL_DISPATCH_SPEECH_MS` of voiced speech
- **THEN** the service logs `wake.preroll_dispatch speech_ms=<value> (one-shot rescue)` at INFO
- **AND** plays the satellite-local post-capture canned ack
- **AND** dispatches the preroll-only WAV to `/listen` asynchronously
- **AND** does NOT play the late-boop, does NOT open a second capture window

#### Scenario: Rescue suppressed when audio was playing

- **WHEN** the resolver was playing music (or a chime was firing) when the wake fired
- **AND** the orchestrator's `/listening/start` response includes `paused:true` (or `chime_ducked:true`)
- **AND** the first window bails on no-speech
- **THEN** the service SHALL NOT run the preroll-rescue
- **AND** falls through to the boop-then-listen second-window flow
- **AND** Reason: the preroll is dominated by the resolver/chime audio that was playing pre-pause; offline VAD on radio voiceovers would fire and dispatch radio audio as if it were a command

### Requirement: Late-boop cue and boop-then-listen second window

When running in `alsa` input mode and the no-speech-bail decision tree does NOT short-circuit via the preroll-rescue above (either because the preroll lacks substantial speech or because audio was playing), the wakeword service SHALL play `sounds/canned/boop.wav` once on the canned-ack ALSA sink (the `plug_C50` alias on production hardware, `plug:dmix` on the UTM dev mirror; overridable via `RADIOBOX_ACK_DEVICE`) AND THEN re-open a second VAD-endpointed capture window so the user can speak their command in response to the cue. The late-boop is a "go ahead, I'm still listening" prompt — not a "gave up" cue. The second window SHALL use `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` (default **3000 ms**) — substantially more patient than the first window's 500 ms, because the user is explicitly waiting for the boop before speaking. If the second window captures speech, the service SHALL dispatch that capture as a normal `/listen` turn (no preroll prepended — the wake phrase is long past). If the second window also no-speeches, the service SHALL log `wake.no_speech_after_boop` and return to wake-listening (no second boop, no third window). The boop SHALL NOT play in `fixture` input mode. If the boop WAV is missing or playback fails on the device, the service SHALL log a WARN diagnostic and return to listening without crashing. To stop the boop tone polluting the second window's leading edge on hardware that mixes mic + speaker on the same device (e.g. UTM), the service SHALL delay the second window's VAD start by ~250 ms after firing the boop.

#### Scenario: Boop-then-listen captures the user's follow-up command

- **WHEN** OpenWakeWord fires at time T in `alsa` mode and the user says only "hey jarvis"
- **AND** the first-window VAD bails on no-speech
- **AND** the preroll-rescue does not apply (or is suppressed by playback)
- **THEN** the service plays `sounds/canned/boop.wav` on the canned-ack sink
- **AND** delays ~250 ms for the boop to drain
- **AND** re-opens VAD-endpointed capture with `no_speech_ms = RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` (default 3000 ms)
- **AND** the user speaks their command within the second window
- **THEN** the service plays the satellite-local post-capture canned ack
- **AND** dispatches the second-window WAV to `/listen` asynchronously
- **AND** logs `wake.boop_then_listen_dispatch speech_ms=<value>` at INFO

#### Scenario: Second window also times out

- **WHEN** the second window opens after the boop
- **AND** no speech is observed within `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS`
- **THEN** the service logs `wake.no_speech_after_boop` at INFO
- **AND** returns to the wake-listening state
- **AND** does NOT play a second boop, does NOT open a third window

#### Scenario: No late-boop when first-window speech is captured

- **WHEN** the first VAD window captures an utterance with `speech_seen=true`
- **THEN** the service does NOT play the late-boop
- **AND** plays the post-capture canned ack as defined in "Satellite-local canned ack on speech detected"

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

### Requirement: AEC reference stream includes post-duck playback level

When the wakeword service runs on hardware with hardware AEC available (e.g. ReSpeaker XVF3800), the AEC reference stream provided to the AEC engine during the VAD-endpointed capture window SHALL reflect the **post-duck** playback level on the resolver, not the pre-duck level. This requirement is asserted to constrain hardware-routing work (e.g. Slice 9 XVF3800 wiring) — implementation lives in the hardware-integration change that wires the AEC reference stream.

#### Scenario: AEC reference matches ducked playback level

- **WHEN** music is playing through the resolver at full volume
- **AND** a wake-word detection fires and `/listening/start` ducks the playback to the configured ducked level
- **AND** the satellite hardware supplies an AEC reference signal to its DSP
- **THEN** the AEC reference signal during the capture window matches the ducked playback level
- **AND** the captured WAV is processed against that reference (residual music is suppressed accordingly)

## REMOVED Requirements

### Requirement: Pre-capture boop cue in alsa mode

**Reason**: Replaced by the late-boop cue defined in "Late-boop cue on no-speech bail-out in alsa mode". The pre-capture boop blocked one-shot phrasing ("hey jarvis play radio 4" in a single breath) by inserting a synchronous ~250 ms audio interlude between wake detection and capture-open, during which the user's command audio was lost or polluted.

**Migration**: The same `sounds/canned/boop.wav` asset is reused at the new late-boop trigger point — no asset change. Code paths that called the synchronous pre-capture `play_boop()` SHALL be removed. The `[cues]` manifest entry for `boop` is preserved. Test fixtures and live `alsa`-mode E2Es that asserted "boop plays before capture" SHALL be reworked to assert the new late-boop semantics (no boop on speech-captured path, late-boop on no-speech path).
