# wake-word-loop spec delta: window-1 no-speech grace 800 ms

Built on the (unarchived) `window1-onset-gate-for-quieter-voices` restatement of
"Wake event triggers a VAD-endpointed capture", which matches the code on main.
Archive that change FIRST, then this one, and diff `openspec/specs/` after each.

## MODIFIED Requirements

### Requirement: Wake event triggers a VAD-endpointed capture

On a wake-word detection above the configured confidence threshold, the service SHALL POST `/listening/start` to the orchestrator (in `alsa` mode only) and SHALL open the VAD-endpointed capture **immediately** after that POST resolves — whether with a pause acknowledgement, a `paused:false` response, a `chime_ducked:true` response, or a timeout/error. The service SHALL NOT play any audio cue between `/listening/start` resolution and capture-open. The capture stream SHALL be prepended with the contents of the pre-capture preroll ring buffer (see "Pre-capture preroll buffer") starting from `wake_detect_time - RADIOBOX_WAKE_PREROLL_MS`, so the wake phrase itself plus any leading command audio is included in the dispatched WAV. The wake phrase SHALL be stripped from the ASR transcript on the orchestrator before the LLM is invoked (see the `speech-understanding` capability's wake-phrase strip requirement). Capture SHALL end as soon as one of the following occurs, whichever is first: (a) speech-end is detected by the VAD (continuous trailing silence of at least `RADIOBOX_WAKE_VAD_TAIL_MS` once speech has been observed); or (b) the elapsed capture time reaches the hard cap `RADIOBOX_WAKE_CAPTURE_MS`; or (c) no speech is detected within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start, in which case the service SHALL run the no-speech-bail decision tree (see "No-speech bail: late-boop and second capture window"). `RADIOBOX_WAKE_CAPTURE_MS` SHALL default to 4000 ms; `RADIOBOX_WAKE_VAD_TAIL_MS` SHALL default to 300 ms; `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` SHALL default to **800 ms** (rendered from inventory as `wake_vad_no_speech_ms`) — long enough not to close window 1 on a user who pauses briefly after the wake word (500 ms did, `.scratch/satellite-post-wake-endpointing/01`), short enough that the late-boop cue after a wake-word-only utterance comes only ~300 ms later than before, with the second-window VAD ("No-speech bail" requirement) giving the user a generous follow-up window.

Before window 1's live capture loop starts, the service SHALL (when `RADIOBOX_WAKE_VAD_PRIME_FROM_PREROLL`, default **true**) feed the preroll slice through the SAME VAD instance the live loop is about to use, with no VAD reset in between ("priming"). This is a root-cause fix for short commands spoken promptly after the wake word, whose speech energy can be mostly or entirely inside the preroll span with only a fast-decaying tail crossing into the live window: the live capture VAD is a stateful, recurrent model, and probing it cold at the exact moment such speech is already mid-decay scores that speech substantially lower than the same audio would score running continuously (as it actually was captured on the hardware microphone). Priming does not alter `vad_endpointed_capture`'s own per-call bookkeeping (speech/silence run counters all still start at zero) — only the underlying model's recurrent state, so a boundary-straddling utterance's post-wake chunks score realistically instead of artificially low. Priming failures SHALL be logged at WARN and swallowed, falling back to today's cold-start behaviour, rather than blocking capture-open.

Window 1's live capture SHALL use its own **onset gate** for deciding that the command has started: a sub-chunk counts toward the speech latch when its VAD probability is at or above `RADIOBOX_WAKE_VAD_ONSET_THRESHOLD` (default **0.35**), and the latch requires `RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS` (default **128 ms**) of consecutive such sub-chunks within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS`. Once speech has latched, every later sub-chunk SHALL be judged against `RADIOBOX_WAKE_VAD_THRESHOLD` (default 0.5) as before, so the end-of-speech tail (`RADIOBOX_WAKE_VAD_TAIL_MS`) is unchanged and a capture does not run on into background audio. The onset gate exists because the shared 0.5 / 200 ms bar is too strict for quieter, higher, far-field voices: Silero scores them at 0.2–0.6 where a close lower voice scores 0.85+, so window 1 bailed (the late boop playing over the speaker mid-sentence) on 13% of higher-voice real commands against 2% for lower voices (`.scratch/family-voice-recognition-gap/01`). The onset gate applies to window 1 only; the after-boop second window and the no-wake follow-up window keep `RADIOBOX_WAKE_VAD_THRESHOLD` and `RADIOBOX_WAKE_VAD_MIN_SPEECH_MS`.

Additionally, before window 1 opens, the service SHALL check whether the last `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS` (default **96 ms**) of the preroll slice was continuously at or above `RADIOBOX_WAKE_VAD_THRESHOLD` (an independent check, using its own throwaway VAD instance, distinct from the priming above). When true, window 1's capture call SHALL relax its onset min-speech gate (`RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS`) to 0 ("any chunk counts") for that call only, and SHALL judge sub-chunks against `RADIOBOX_WAKE_VAD_THRESHOLD` rather than the onset threshold, exactly as before the onset gate existed — the sustained-speech evidence that gate normally requires from the live window was already supplied by the preroll. This mechanism is scoped to window 1 only; the after-boop second window and the no-wake follow-up window (which have no preroll context) are unaffected. `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS=0` disables this relaxation unconditionally.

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
- **AND** the user says a short imperative ("stop", "resume") immediately after the wake word, such that its speech energy is mostly inside the preroll span and only a brief decaying tail (well under `RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS`) crosses into the live capture window
- **AND** the last `RADIOBOX_WAKE_VAD_PREROLL_BOUNDARY_MS` of the preroll was continuously at or above `RADIOBOX_WAKE_VAD_THRESHOLD`
- **THEN** the service primes the live capture VAD with the preroll audio before window 1 opens
- **AND** window 1's capture call uses `min_speech_ms=0` instead of the configured `RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS`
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
- **AND** window 1's capture call uses the onset gate (`RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS`, `RADIOBOX_WAKE_VAD_ONSET_THRESHOLD`) unconditionally


#### Scenario: A quieter voice's command start clears the onset gate instead of bailing

- **WHEN** OpenWakeWord reports a detection above threshold while running in `alsa` input mode
- **AND** the preroll boundary check is false
- **AND** the speaker continues straight into a command whose VAD probabilities in window 1 sit between `RADIOBOX_WAKE_VAD_ONSET_THRESHOLD` and `RADIOBOX_WAKE_VAD_THRESHOLD` for at least `RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS` consecutively
- **THEN** window 1 latches speech and does not take the no-speech bail
- **AND** no late boop plays over the speaker
- **AND** the capture then endpoints on `RADIOBOX_WAKE_VAD_TAIL_MS` of sub-chunks below `RADIOBOX_WAKE_VAD_THRESHOLD`

#### Scenario: The onset gate is window 1 only

- **WHEN** window 1 bails and the after-boop second window opens, or a no-wake follow-up window opens
- **THEN** that window's capture uses `RADIOBOX_WAKE_VAD_THRESHOLD` and `RADIOBOX_WAKE_VAD_MIN_SPEECH_MS`, with no onset threshold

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

### Requirement: Late-boop cue and boop-then-listen second window

When running in `alsa` input mode and the first-window VAD-endpointed capture terminates on a no-speech bail, the wakeword service SHALL play `sounds/canned/boop.wav` once on the canned-ack ALSA sink. Before playing it, if the speaker warm-up (capability `speaker-warmup`) is still in flight at the bail, the service SHALL defer the boop until the gate-open lead-in has elapsed — `min(WARMUP_LEAD_IN_MS, WARMUP_MAX_LEAD_IN_MS)` measured from the warm-up's start, cumulative across superseding wakes (a re-wake that restarts the poke does not reset the clock) — so the cue lands after the amplifier's signal-sense gate has opened rather than being silently swallowed on the first wake after a long idle. Warm turns (warm-up already ended, skipped, or never started) SHALL add no delay, and the second window's no-speech clock SHALL start from when the boop actually plays. The canned-ack sink is the `plug_C50` alias on production hardware, `plug:dmix` on the UTM dev mirror (overridable via `RADIOBOX_ACK_DEVICE`). After the boop the service SHALL re-open a second VAD-endpointed capture window so the user can speak their command in response to the cue. The late-boop is a "go ahead, I'm still listening" prompt — not a "gave up" cue. The second window SHALL use `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` (default **6000 ms**) — substantially more patient than the first window's 800 ms, because the user is explicitly waiting for the boop before speaking. If the second window captures speech, the service SHALL dispatch that capture as a normal `/listen` turn (no preroll prepended — the wake phrase is long past), AND SHALL NOT play the speech-end tick or schedule the deferred speech ack on this branch (the boop already provided the "I'm listening" feedback; a tick on second-window speech-end would be a third cue in a short span). If the second window also no-speeches, the service SHALL play `sounds/canned/i-didnt-catch-that.wav` on the canned-ack ALSA sink (fire-and-forget, non-blocking — the same failure tolerance as the boop: a missing WAV logs WARN once and the bail proceeds without the cue rather than crashing), SHALL log `wake.no_speech_after_boop`, and SHALL return to wake-listening (no second boop, no third window). This is the double no-speech-bail spoken cue: a user who heard the "go ahead" boop and then got nothing is told the box gave up, rather than being left in silence. The boop SHALL NOT play in `fixture` input mode, and the `i-didnt-catch-that` cue is unreachable in `fixture` mode by construction (the second window itself is never opened there). If the boop WAV is missing or playback fails on the device, the service SHALL log a WARN diagnostic and return to listening without crashing. To stop the boop tone polluting the second window's leading edge on hardware that mixes mic + speaker on the same device (e.g. UTM), the service SHALL delay the second window's VAD start by ~250 ms after firing the boop.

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
