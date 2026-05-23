## ADDED Requirements

### Requirement: Speech-end tick and deferred speech ack

When the VAD-endpointed first-window capture loop terminates with `speech_seen=true` and `no_speech_bailed=false` (i.e. the main wake → speech-end branch), the satellite SHALL:

1. **Play a speech-end tick** — a short non-speech cue from `sounds/canned/tick.wav` on the canned-ack ALSA sink, in a background thread, immediately on speech-end. The tick SHALL be sonically distinct from the wake boop (different pitch contour, envelope, duration) so the user does not confuse them after a wake-then-bail-then-retry sequence. The tick SHALL be ≤120 ms long so it cannot collide audibly with any subsequent result WAV.
2. **Schedule a deferred speech ack** — a randomly-selected WAV from the existing `[acks]` phrase set (`right_you_are`, `aye_alright`, `will_do`) is scheduled to fire on the canned-ack ALSA sink after `RADIOBOX_ACK_GRACE_MS` ms (default **1500 ms**) — IF and only IF no result-bearing dispatch has arrived from the orchestrator before the timer fires.

Both cues SHALL be non-blocking with respect to the `/listen` upload: the dispatch SHALL fire in parallel and SHALL NOT wait for either cue.

The deferred speech ack timer SHALL be **cancelled before firing** by either of the following result-bearing arrivals:

- A POST to `/play-canned/<id>` (orchestrator-driven canned confirmation).
- A POST to the satellite's `/say` endpoint (Piper-rendered confirmation), if exposed.

Once the deferred ack has started playing (i.e. the timer fired), it SHALL play to completion. The satellite SHALL NOT stop the ack mid-playback in response to a subsequent result-bearing arrival.

The tick SHALL be suppressed (NOT played) on these branches:

- **`wake.capture_after_boop`** — the late-boop already provided the "I'm listening" feedback for the second capture window, so a tick on the second-window speech-end would be a third cue in a short span.
- **Preroll-rescue dispatch** — the user already finished speaking before the wake fired; there is no "speech-end" moment for the user to anchor a cue to.

The deferred speech ack SHALL be:

- **Suppressed on `wake.capture_after_boop`** with successful second-window dispatch — same rationale as the tick suppression above; the result still plays on success.
- **Still scheduled on preroll-rescue dispatch** — there is a window in which the orchestrator might be slow, and the deferred ack at +1500 ms provides the "still working" cue.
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
- **AND** the boop WAV's dominant pitch contour SHALL remain rising (unchanged from today)
- **AND** the tick WAV's centre frequency SHALL differ from the boop WAV's centre frequency by ≥200 Hz
- **AND** the tick WAV's amplitude envelope SHALL be percussive (fast attack, fast decay) — not the sustained sine of the boop

#### Scenario: Tick is suppressed on after-boop second-window dispatch

- **WHEN** the first-window VAD bails on no-speech
- **AND** the late-boop fires and the second window captures speech with `speech_seen=true`
- **THEN** the satellite does NOT play the speech-end tick
- **AND** the satellite does NOT schedule the deferred speech ack
- **AND** the satellite dispatches the second-window WAV to `/listen` as normal

#### Scenario: Tick is suppressed on preroll-rescue dispatch; deferred ack is still scheduled

- **WHEN** the first-window VAD bails on no-speech
- **AND** the preroll-rescue gate fires and dispatches the preroll-only WAV to `/listen`
- **THEN** the satellite does NOT play the speech-end tick (no user-anchored speech-end moment)
- **AND** the satellite SHALL schedule the deferred speech ack at `T_rescue_dispatch + RADIOBOX_ACK_GRACE_MS`
- **AND** the deferred ack is cancelled by the orchestrator's result-bearing dispatch under the same rules as the main branch

#### Scenario: No cues on no-speech bail branches

- **WHEN** the wake word is detected but the first window bails on no-speech AND the preroll-rescue gate does NOT fire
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
- **AND** the satellite still dispatches the captured WAV to `/listen`

## REMOVED Requirements

### Requirement: Satellite-local canned ack on speech detected

**Reason:** Replaced by "Speech-end tick and deferred speech ack" (above). The eager-ack model produced two distinct user-visible bugs: audible overlap on fast canned turns (~300 ms of overlap between the 720 ms ack and the result WAV on a different ALSA sink) and 1.6–17 s of post-ack silence on slow LLM turns. The new requirement splits the two roles the ack was doing into two cues fired at the right moments: a short non-speech tick at speech-end for the "I heard you" signal, and a deferred ack at +grace_ms for the "I'm still working" signal that is cancelled if a result-bearing dispatch arrives first.

**Migration:** No external API change. The satellite's `/play-canned/<id>` and `/say` HTTP contracts are unchanged. The behavioural change is the ack timing and the new `tick` cue at speech-end. Three new env vars (`RADIOBOX_ACK_GRACE_MS`, `RADIOBOX_TICK_ENABLED`, `RADIOBOX_TICK_VOLUME_DB`) are added with safe defaults; no override is required for production.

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
- **AND** plays the speech-end tick AND schedules the deferred speech ack in parallel with the dispatch (see "Speech-end tick and deferred speech ack")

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
- **AND** plays the speech-end tick AND schedules the deferred speech ack in parallel with the dispatch (see "Speech-end tick and deferred speech ack")

#### Scenario: No-speech bail-out runs the rescue / boop-then-listen decision tree

- **WHEN** the wake word is detected but no speech is observed by the VAD within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` of capture start
- **THEN** the service stops the first-window capture without writing or dispatching it directly
- **AND** does NOT play the speech-end tick
- **AND** does NOT schedule the deferred speech ack
- **AND** logs a `wake.no_speech` diagnostic at INFO
- **AND** evaluates the preroll-rescue gate (see "Preroll-rescue for short one-shot commands") — if the preroll holds a substantial utterance (typically `≥ RADIOBOX_WAKE_PREROLL_DISPATCH_SPEECH_MS` of voiced speech) AND nothing was playing at wake-detect time, the service dispatches the preroll-only WAV and skips the late-boop
- **AND** otherwise plays the late-boop cue on the canned-ack ALSA sink, then opens a second VAD-endpointed capture window (see "Late-boop cue and boop-then-listen second window")

#### Scenario: Sub-threshold input is ignored

- **WHEN** OpenWakeWord reports activity below the configured confidence threshold
- **THEN** the service does not capture an utterance window
- **AND** does not dispatch to the orchestrator

### Requirement: Canned ack phrase set is reproducibly baked at build time

A canned phrase set SHALL be defined in `sounds/canned/manifest.toml` (phrase id → utterance text), and pre-rendered into committed WAVs at `sounds/canned/<phrase_id>.wav` by a deterministic build-time bake target. The bake target SHALL run the same Piper binary and voice model that is shipped to the runtime TTS container (currently `en_GB-northern_english_male-medium` in `tts/Containerfile`), so baked WAVs and runtime Piper output are voice-consistent. The bake target SHALL run from a fresh checkout with no Pi or running service required, and SHALL be invokable as a single Make target. The satellite container image SHALL include `sounds/canned/` so the WAVs are present on the Pi at startup.

The bake target SHALL skip the `[cues]` section of the manifest. Entries under `[cues]` are non-speech assets (e.g. the pre-capture boop tone, the speech-end tick) that are not Piper-renderable from text; their WAVs are produced by separate dedicated generators (e.g. `scripts/gen-boop.py`, `scripts/gen-tick.py`) and committed alongside the script. Piper-rendering a cue id would overwrite the committed tone asset with TTS output and is forbidden.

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

### Requirement: Preroll-rescue for short one-shot commands

When running in `alsa` input mode, the first-window VAD-endpointed capture terminates on no-speech bail, AND the orchestrator's `/listening/start` response indicates nothing was playing (neither `paused:true` nor `chime_ducked:true`), the wakeword service SHALL run an offline silero VAD pass over the preroll-buffer slice and count voiced-speech chunks. If the preroll holds at least `RADIOBOX_WAKE_PREROLL_DISPATCH_SPEECH_MS` (default **600 ms**) of voiced speech, the service SHALL treat the preroll as a one-shot dispatch: schedule the deferred speech ack (per "Speech-end tick and deferred speech ack") and dispatch the preroll-only WAV to `/listen` asynchronously, then return to the wake-listening state. The service SHALL NOT play the speech-end tick on this branch (there is no user-anchored speech-end moment — the user finished speaking before wake fired). The service SHALL NOT play the late-boop on this branch. This rescue path catches the case where OpenWakeWord fires LATE relative to a short command like "hey jarvis stop" — the entire command lives in the preroll while the live capture sees only post-command silence.

The rescue path SHALL be suppressed when the orchestrator reported something was playing. The preroll under playback is full of resolver/chime audio, not the user's command; the offline VAD would fire on voiceovers and dispatch nonsense (UTM evidence, 2026-05-12). Under playback, the no-speech-bail decision falls through to the boop-then-listen second window instead.

#### Scenario: One-shot "hey jarvis stop" rescues via preroll dispatch

- **WHEN** OpenWakeWord fires at time T in `alsa` mode after a fast "hey jarvis stop" utterance
- **AND** capture-open at T+ε sees only trailing silence (the "stop" already finished in the preroll)
- **AND** the first window bails on no-speech within `RADIOBOX_WAKE_VAD_NO_SPEECH_MS`
- **AND** the `/listening/start` response showed no audio was playing
- **AND** offline VAD over the preroll reports ≥ `RADIOBOX_WAKE_PREROLL_DISPATCH_SPEECH_MS` of voiced speech
- **THEN** the service logs `wake.preroll_dispatch speech_ms=<value> (one-shot rescue)` at INFO
- **AND** does NOT play the speech-end tick
- **AND** schedules the deferred speech ack at `T_rescue_dispatch + RADIOBOX_ACK_GRACE_MS`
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

When running in `alsa` input mode and the no-speech-bail decision tree does NOT short-circuit via the preroll-rescue above (either because the preroll lacks substantial speech or because audio was playing), the wakeword service SHALL play `sounds/canned/boop.wav` once on the canned-ack ALSA sink (the `plug_C50` alias on production hardware, `plug:dmix` on the UTM dev mirror; overridable via `RADIOBOX_ACK_DEVICE`) AND THEN re-open a second VAD-endpointed capture window so the user can speak their command in response to the cue. The late-boop is a "go ahead, I'm still listening" prompt — not a "gave up" cue. The second window SHALL use `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` (default **3000 ms**) — substantially more patient than the first window's 500 ms, because the user is explicitly waiting for the boop before speaking. If the second window captures speech, the service SHALL dispatch that capture as a normal `/listen` turn (no preroll prepended — the wake phrase is long past), AND SHALL NOT play the speech-end tick or schedule the deferred speech ack on this branch (the boop already provided the "I'm listening" feedback; a tick on second-window speech-end would be a third cue in a short span). If the second window also no-speeches, the service SHALL log `wake.no_speech_after_boop` and return to wake-listening (no second boop, no third window). The boop SHALL NOT play in `fixture` input mode. If the boop WAV is missing or playback fails on the device, the service SHALL log a WARN diagnostic and return to listening without crashing. To stop the boop tone polluting the second window's leading edge on hardware that mixes mic + speaker on the same device (e.g. UTM), the service SHALL delay the second window's VAD start by ~250 ms after firing the boop.

#### Scenario: Boop-then-listen captures the user's follow-up command

- **WHEN** OpenWakeWord fires at time T in `alsa` mode and the user says only "hey jarvis"
- **AND** the first-window VAD bails on no-speech
- **AND** the preroll-rescue does not apply (or is suppressed by playback)
- **THEN** the service plays `sounds/canned/boop.wav` on the canned-ack sink
- **AND** delays ~250 ms for the boop to drain
- **AND** re-opens VAD-endpointed capture with `no_speech_ms = RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` (default 3000 ms)
- **AND** the user speaks their command within the second window
- **THEN** the service does NOT play the speech-end tick
- **AND** the service does NOT schedule the deferred speech ack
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

#### Scenario: Live-mode wake stop pauses, plays boop, captures, plays tick, defers ack, gets cancelled by canned stop, does not unpause

- **WHEN** playback has been started through the deployed voice path
- **AND** resolver `/state` reports `playing`
- **AND** the wakeword service is running in `alsa` mode and a wake event is triggered (live mic or injected via ALSA loopback)
- **AND** the captured utterance resolves to `Playback(Stop)`
- **THEN** wakeword logs report calling `/listening/start` and receiving `paused: true`
- **AND** wakeword logs report playing the pre-capture boop cue before opening capture
- **AND** wakeword logs report opening the capture immediately after the boop returns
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
