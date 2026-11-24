# wake-word-loop spec delta: window 1 onset gate for quieter voices

## MODIFIED Requirements

### Requirement: Wake event triggers a VAD-endpointed capture

On a wake-word detection above the configured confidence threshold, the service SHALL POST `/listening/start` to the orchestrator (in `alsa` mode only) and SHALL open the VAD-endpointed capture **immediately** after that POST resolves — whether with a pause acknowledgement, a `paused:false` response, a `chime_ducked:true` response, or a timeout/error. The service SHALL NOT play any audio cue between `/listening/start` resolution and capture-open. The capture stream SHALL be prepended with the contents of the pre-capture preroll ring buffer (see "Pre-capture preroll buffer") starting from `wake_detect_time - RADIOBOX_WAKE_PREROLL_MS`, so the wake phrase itself plus any leading command audio is included in the dispatched WAV. The wake phrase SHALL be stripped from the ASR transcript on the orchestrator before the LLM is invoked (see the `speech-understanding` capability's wake-phrase strip requirement). Capture SHALL end as soon as one of the following occurs, whichever is first: (a) speech-end is detected by the VAD (continuous trailing silence of at least `RADIOBOX_WAKE_VAD_TAIL_MS` once speech has been observed); or (b) the elapsed capture time reaches the hard cap `RADIOBOX_WAKE_CAPTURE_MS`; or (c) no speech is detected within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start, in which case the service SHALL run the no-speech-bail decision tree (see "No-speech bail: late-boop and second capture window"). `RADIOBOX_WAKE_CAPTURE_MS` SHALL default to 4000 ms; `RADIOBOX_WAKE_VAD_TAIL_MS` SHALL default to 300 ms; `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` SHALL default to **500 ms** — short enough to keep the late-boop cue snappy after a wake-word-only utterance, with the second-window VAD ("No-speech bail" requirement) giving the user a generous follow-up window.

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
- **A window-1 dispatch that rests only on the relaxed preroll-boundary gate** — `preroll_boundary_speech` was true AND the live window's own speech fell short of window 1's onset min-speech gate (`RADIOBOX_WAKE_VAD_ONSET_MIN_SPEECH_MS`). That capture may be nothing but the wake word's trailing decay, in which case the turn short-circuits to the orchestrator's boop and the user hears "got your command" followed ~600 ms later by "go ahead" — two cues that contradict each other (observed on the dev VM 2026-07-30). The satellite cannot separate that from a genuine short command at tick time, and per the wake-word-only scenario above it never will on amplitude alone; it does not need to, because the cost of guessing wrong here is one missing cue rather than a lost turn. The satellite SHALL log `wake.tick_held` with the observed and required speech-ms when it holds the tick. The dispatch itself SHALL be unaffected — this rule governs the cue only — and the deferred speech ack SHALL still be scheduled, so a genuine short command with a slow answer is still acknowledged.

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
