# voice-timers Specification

## Purpose
TBD - created by archiving change voice-timers. Update Purpose after archive.

## Requirements

### Requirement: Voice command starts a timer

The system SHALL accept voice utterances of the form "set a [N] [unit] timer" or "set a timer for [N] [unit]", where unit is `second(s)`, `minute(s)`, or `hour(s)`, and SHALL start an in-memory countdown timer of duration N. Gemma SHALL convert the duration phrase to integer seconds and select the `start_timer` tool; the orchestrator SHALL dispatch directly to `TimerService` with no further parsing.

The confirmation the system speaks depends on how the winning `start_timer` tool call was extracted:

- **Structured extraction** (the model returned a structured `tool_calls` entry — the overwhelming majority of turns): the system SHALL play a canned-WAV confirmation ("Timer set for N minutes") for durations covered by the canned set, or a Piper-synthesised fallback otherwise. This confirmation text and canned-WAV selection are unchanged from prior behaviour — there is no additional UX cost on clean input.
- **Low-trust (salvaged) extraction** — the winning `start_timer` tool call was recovered from the model's free-form prose reply instead of a structured `tool_calls` entry (`tool_call.salvaged_from_prose`, e.g. observed on ASR-garbled utterances the skill picker nonetheless classified with high confidence — see the 2026-07-24 incident where "forward wine, 25 minutes." was misrouted to `timer` and salvaged into `start_timer(duration_secs=1500, ...)`): the timer SHALL still arm exactly as it would on the structured path, but the system SHALL speak an announce+undo confirmation instead of the canned/Piper ack — "Started a timer for N minutes — say cancel to undo." — ALWAYS via Piper (no canned WAV exists, or should exist, for this wording, so it stays audibly distinguishable from the trusted-path ack). The undo instruction rides the existing `cancel_timer` voice command; no separate undo mechanism exists or is required. A salvaged `start_timer` SHALL NOT arm without SOME spoken confirmation — silence is never a valid outcome for a state-changing action reached via low-trust extraction.

The system SHALL support up to **4 concurrent timers**. `start_timer` SHALL ADD a timer rather than replace the running one. When a 5th timer is requested at the cap, the system SHALL refuse politely (spoken refusal: "You already have four timers — cancel one first.") and SHALL NOT destroy any running timer implicitly. The at-cap refusal is unaffected by whether the request was salvaged (no timer is armed either way).

#### Scenario: Set a 10 minute timer from voice

- **WHEN** the user says "Hey Jarvis, set a 10 minute timer"
- **AND** no timer is currently running
- **THEN** the timer skill's closed-vocabulary regex claims the utterance as `start_timer(duration_secs=600)`, with no LLM call
- **AND** the orchestrator records a single Timer with duration=600s and started_at=now via `TimerService::set`
- **AND** the confirmation seam dispatches the canned WAV `timer-set-10-minutes` to the satellite (`POST /play-canned/timer-set-10-minutes`), falling back to Piper "Timer set for 10 minutes" only if the WAV is missing

#### Scenario: Second timer adds instead of replacing

- **WHEN** the user says "Hey Jarvis, set a 5 minute timer"
- **AND** a timer is already running with 3 minutes left
- **THEN** a second 5-minute timer starts counting down alongside the first
- **AND** the confirmation seam dispatches the canned WAV `timer-set-5-minutes` to the satellite (`POST /play-canned/timer-set-5-minutes`)
- **AND** the first timer is unaffected

#### Scenario: Fifth timer at the cap is refused

- **WHEN** four timers are running and the user requests another
- **THEN** the system speaks a refusal naming the cap (Piper-synthesised)
- **AND** all four running timers are unaffected

#### Scenario: Variant phrasings are accepted

- **WHEN** the user says any of: "set a timer for 10 minutes" / "set a 10 minute timer" / "set a timer for ten minutes"
- **THEN** Gemma converts each to `duration_secs=600` and emits `start_timer`
- **AND** the orchestrator records a 600-second timer in all three cases
- **AND** the same canned confirmation is returned

#### Scenario: Salvaged start_timer arms but speaks an announce+undo confirmation

- **WHEN** a `/listen` turn's scoped timer extraction fails to return a structured tool call and Gemma's reply is recovered via prose-salvage into `start_timer(duration_secs=1500, heard_text="forward wine, 25 minutes.")`
- **THEN** the orchestrator still records a 1500-second Timer via `TimerService::set` — the state change executes exactly as it would on the structured path
- **AND** the spoken confirmation is "Started a timer for 25 minutes — say cancel to undo." synthesised via Piper, NOT the canned "Timer set for 25 minutes" wording
- **AND** the response result payload includes `"salvaged": true`
- **AND** the dispatch is logged with `state_change.salvaged=true` for the nightly turn audit

#### Scenario: A salvaged non-arming timer command is unaffected

- **WHEN** the winning tool call is `cancel_timer` and it was recovered via prose-salvage
- **THEN** the orchestrator cancels the addressed timer exactly as on the structured path
- **AND** the spoken confirmation remains the unchanged "Timer cancelled." — cancelling already discloses the state change that occurred, so no separate undo affordance is added
- **AND** the dispatch is still logged with `state_change.salvaged=true` for audit purposes, even though the spoken text does not change

### Requirement: Addressing "the timer" with multiple timers running

Until label-aware utterances ship (multi-timer intent surface), the single-timer voice commands (`cancel_timer`, `pause_timer`, `resume_timer`, `extend_timer`, `query_timer`) SHALL address: the only timer when exactly one is running, otherwise the **most recently set** timer. The timer service SHALL additionally expose an ambiguity signal (`Ambiguous { candidates }`) for the future disambiguation dialogue, unused by the voice surface today.

#### Scenario: Bare cancel with two timers cancels the most recent

- **WHEN** two timers are running and the user says "cancel the timer"
- **THEN** the most recently set timer is cancelled
- **AND** the other timer keeps running

### Requirement: Voice command cancels the running timer

The system SHALL accept "cancel [the] timer" and stop the running timer if one exists. Gemma SHALL select the `cancel_timer` tool only when the user names the timer object explicitly — bare `cancel` SHALL NOT trigger `cancel_timer` (the system prompt enforces this). If no timer is running, the system SHALL play "No timer running" rather than silently doing nothing.

#### Scenario: Cancel an active timer

- **WHEN** the user says "Hey Jarvis, cancel the timer"
- **AND** a timer is running
- **THEN** the timer skill's closed-vocabulary regex claims the utterance as `cancel_timer`, with no LLM call
- **AND** the orchestrator removes the timer from state via `TimerService::cancel`
- **AND** persists the empty state to disk
- **AND** the confirmation seam dispatches the canned WAV `timer-cancelled` to the satellite (`POST /play-canned/timer-cancelled`)

#### Scenario: Cancel with no timer running

- **WHEN** the user says "Hey Jarvis, cancel the timer"
- **AND** no timer is running
- **THEN** the orchestrator's `TimerService::cancel` returns `None`
- **AND** the confirmation seam dispatches the canned WAV `no-timer-running` to the satellite (`POST /play-canned/no-timer-running`)
- **AND** the response result carries `had_timer: false`

#### Scenario: Bare "cancel" is not a timer command (prompt-enforced)

- **WHEN** the user says "Hey Jarvis, cancel"
- **THEN** Gemma SHOULD NOT select `cancel_timer` (per the system prompt's disambiguation rules)
- **AND** Gemma either selects another tool or refuses; the orchestrator dispatches whatever Gemma chose

### Requirement: Voice commands pause and resume the running timer

The system SHALL accept "pause [the] timer" and "resume [the] timer" and SHALL pause/resume the running timer accordingly. Gemma SHALL select `pause_timer` / `resume_timer` only when the user names the timer object explicitly — bare `pause` / `resume` are reserved for radio control via `playback_control` (the system prompt enforces this).

#### Scenario: Pause an active timer

- **WHEN** the user says "Hey Jarvis, pause the timer"
- **AND** a timer is running with 240s remaining
- **THEN** the timer skill's closed-vocabulary regex claims the utterance as `pause_timer`, with no LLM call
- **AND** the orchestrator records paused_at=now on the timer via `TimerService::pause`
- **AND** the timer no longer counts down toward firing
- **AND** the confirmation seam dispatches the canned WAV `timer-paused` to the satellite (`POST /play-canned/timer-paused`)

#### Scenario: Resume a paused timer

- **WHEN** the user says "Hey Jarvis, resume the timer"
- **AND** a timer is paused with 240s remaining
- **THEN** the timer skill's closed-vocabulary regex claims the utterance as `resume_timer`, with no LLM call
- **AND** the orchestrator clears paused_at and adjusts started_at so 240s remain via `TimerService::resume`
- **AND** the confirmation seam dispatches the canned WAV `timer-resumed` to the satellite (`POST /play-canned/timer-resumed`)

#### Scenario: Bare "pause" routes to radio, not timer (prompt-enforced)

- **WHEN** the user says "Hey Jarvis, pause"
- **THEN** Gemma selects `playback_control(action="pause")`, NOT `pause_timer`
- **AND** the orchestrator dispatches the radio pause path

### Requirement: Voice command extends the running timer

The system SHALL accept "add [N] [unit] [to the timer]" and SHALL extend the running timer's remaining duration by N. Gemma SHALL convert the delta to seconds and emit `extend_timer(delta_secs=…)`. If no timer is running, the system SHALL play "No timer running".

#### Scenario: Extend an active timer

- **WHEN** the user says "Hey Jarvis, add 5 minutes to the timer"
- **AND** a timer is running with 60s remaining
- **THEN** the timer skill's closed-vocabulary regex claims the utterance as `extend_timer(delta_secs=300)`, with no LLM call
- **AND** the orchestrator extends the timer to 360s remaining (60 + 300) via `TimerService::extend`
- **AND** the confirmation seam dispatches the canned WAV `added-5-minutes` to the satellite (`POST /play-canned/added-5-minutes`)

### Requirement: Voice query reports remaining time

The system SHALL accept "how long left [on the timer]" / "how much time [is] left" and SHALL respond with the remaining time. The response SHALL be Piper-synthesised speech (not a canned WAV) because the duration value varies. Gemma SHALL select `query_timer`. If no timer is running, the system SHALL play the canned "No timer running".

#### Scenario: Query remaining time

- **WHEN** the user says "Hey Jarvis, how long left"
- **AND** a timer is running with 245s remaining
- **THEN** the timer skill's closed-vocabulary regex claims the utterance as `query_timer`, with no LLM call
- **AND** the orchestrator computes the remaining time at its injected clock
- **AND** the confirmation seam has Piper synthesise "4 minutes and 5 seconds remaining." (no canned WAV is dispatched)
- **AND** the response result carries `remaining_secs: 245`

### Requirement: Timer firing plays a chime that ducks the radio

When a timer reaches zero, the system SHALL trigger a chime via the satellite's dedicated chime audio sink. If radio audio is currently playing, the chime SHALL duck the radio by attenuating the playback volume by approximately 20 dB for the duration of the chime, then restore the original volume. The chime SHALL repeat or loop for at most 60 seconds before auto-silencing if not acknowledged.

When two timers expire within the same poll tick, BOTH SHALL produce fire events (none silently dropped). How overlapping fires are voiced/queued is the multi-timer fire-pipeline's scope (part 2 of the multi-timer series); this capability guarantees the events exist.

#### Scenario: Same-tick double expiry emits two fire events

- **WHEN** two timers reach zero within the same poller tick
- **THEN** the timer service emits a fire event for each

#### Scenario: Chime fires while no audio is playing

- **WHEN** a timer reaches zero
- **AND** no audio is playing (resolver state is `idle`)
- **THEN** the satellite plays the chime WAV via the dedicated chime sink
- **AND** the chime plays through to completion without ducking anything

#### Scenario: Chime fires while radio is playing

- **WHEN** a timer reaches zero
- **AND** live radio is playing on the resolver
- **THEN** the orchestrator instructs the resolver to attenuate playback volume by ~20 dB
- **AND** the satellite plays the chime WAV via the dedicated chime sink
- **AND** when the chime completes (or is acknowledged), the orchestrator instructs the resolver to restore the original volume
- **AND** the radio playback is uninterrupted (no pause/resume)

#### Scenario: Chime auto-silences after 60 seconds

- **WHEN** a chime has been playing for 60 seconds without acknowledgement
- **THEN** the satellite stops the chime
- **AND** the radio (if ducked) is restored to original volume
- **AND** the fired timer is no longer in timer state (a timer leaves the timer list when it fires; no fired-and-unacked state is kept)

### Requirement: Bare "stop" silences a firing chime regardless of radio state

While a timer chime is actively playing, the orchestrator SHALL interpret Gemma's `playback_control(action="stop")` (the tool selected for bare "stop") as "silence the chime" regardless of whether radio is also playing. The override is implemented as an inline check at the top of `process_resolved_listen` keyed on `chime.is_active()` — Gemma cannot observe runtime chime state, so the orchestrator owns the override.

#### Scenario: Stop during chime silences only the chime

- **WHEN** a chime is playing and the radio is also playing
- **AND** the user says "Hey Jarvis, stop"
- **AND** Gemma resolves the utterance to `playback_control(action="stop")`
- **THEN** the orchestrator detects `chime.is_active()` is true
- **AND** calls `chime.silence()` (which POSTs satellite `/chime/stop`) instead of `resolve::stop()`
- **AND** the response envelope has `tool: "silence_chime"`
- **AND** the radio (if ducked) keeps playing; the chime task's restore step un-ducks it

#### Scenario: Stop with no chime stops the radio as today

- **WHEN** no chime is playing
- **AND** radio is playing
- **AND** the user says "Hey Jarvis, stop"
- **THEN** the playback-control stop regex claims the bare "stop" that is left once the wake phrase is stripped, as `playback_control(action="stop")`, with no LLM call
- **AND** the orchestrator skips the chime override and dispatches the existing playback-stop path
- **AND** the timer state is unaffected

### Requirement: Panic verb silences chime, cancels timer, and stops radio in one command

The system SHALL accept "stop everything" / "shut up" / "cancel everything" as a panic verb. Gemma SHALL select the `stop_everything` tool for these utterances. The orchestrator SHALL cancel any running timer, silence any active chime, stop radio playback, and pause Spotify on the Radiobox when it is playing there (whatever the current provider) in a single dispatch arm. The Spotify pause SHALL be aimed at the device the last play started on, so a session that has moved to another device is left alone. When Spotify is not playing on the Radiobox the panic verb SHALL make no Spotify request. A failed Spotify pause SHALL be logged and not spoken.

#### Scenario: Panic verb during chime and radio

- **WHEN** a chime is firing AND radio is playing AND one or more timers are set
- **AND** the user says "Hey Jarvis, stop everything"
- **THEN** the stop-everything skill's regex claims the utterance as `stop_everything`, with no LLM call
- **AND** the orchestrator's `execute_stop_everything` cancels ALL running timers, then silences the chime, then stops playback
- **AND** the response result carries `cancelled_timer: true` and `cancelled_timer_count`
- **AND** the confirmation seam dispatches the canned WAV `stopped-everything` to the satellite (`POST /play-canned/stopped-everything`)

#### Scenario: Panic verb pauses Spotify playing on the Radiobox whatever the provider

- **WHEN** a BBC stream is playing AND Spotify was started on the Radiobox from a phone, so both play
- **AND** the user says "Hey Jarvis, stop everything"
- **THEN** the BBC stream stops AND Spotify is paused on the device the last play started on
- **AND** neither source resumes on the next listen window

#### Scenario: Panic verb with Spotify idle makes no Spotify request

- **WHEN** Spotify is not playing on the Radiobox
- **AND** the user says "Hey Jarvis, stop everything"
- **THEN** the radio stops as before AND no Spotify request is made

### Requirement: Timer state persists across orchestrator restarts

The orchestrator SHALL persist timer state to a JSON file on disk and SHALL reload it on startup. A timer that was running before a restart SHALL continue counting down toward its original target time after restart, accounting for elapsed wall-clock time during the restart. A timer whose target time has already passed during the restart SHALL fire immediately on reload.

Timer state SHALL persist as a versioned envelope `{ "version": 2, "timers": [...] }`. On load the orchestrator SHALL also accept the legacy bare single-`Timer` JSON shape, migrating it to a single-element collection, so a running timer survives the upgrade deploy. Load SHALL never crash on unparseable state. (Rollback to a pre-envelope build is lossy-but-safe by recorded decision: the old loader discards the envelope and starts empty.)

#### Scenario: Legacy state file survives the upgrade

- **WHEN** the orchestrator restarts with a v1 (bare `Timer` object) state file on disk
- **THEN** that timer loads as the sole member of the collection and continues counting down

#### Scenario: Timer survives a Quadlet redeploy

- **GIVEN** a timer is running with 120s remaining and 30s elapsed
- **WHEN** the orchestrator container is restarted (e.g. `make deploy-pi`)
- **AND** the restart takes 15 seconds wall-clock
- **THEN** on startup, the orchestrator reloads the timer state
- **AND** the timer reports 105s remaining (120 − 15)
- **AND** the timer continues counting down

#### Scenario: Timer fires on reload if target time passed during restart

- **GIVEN** a timer is running with 5s remaining
- **WHEN** the orchestrator is restarted and the restart takes 30 seconds wall-clock
- **THEN** on startup, the orchestrator detects the timer should have fired
- **AND** triggers the chime immediately
- **AND** the timer transitions to fired state

### Requirement: Non-timer utterances continue to use existing tool handlers

Utterances that don't match a timer tool SHALL be dispatched to the appropriate non-timer tool (`play_live_radio`, `play_audio`, `playback_control`, `now_playing`, `add_to_shopping_list`) and handled by that tool's owning skill (e.g. the BBC skill's `dispatch_live_station`); Gemma selects the tool only for phrasings no closed-vocabulary skill claims. No special "timer-vocab reject" path SHALL exist — the seven timer tools coexist with the non-timer tools in Gemma's function-calling surface, and tool selection is Gemma's responsibility.

#### Scenario: Non-timer utterance dispatches as today

- **WHEN** the user says "Hey Jarvis, play Radio 4"
- **THEN** the BBC skill's closed-vocab live-station regex claims the turn without an LLM call and resolves it to the Radio 4 live station
- **AND** the orchestrator dispatches it via the BBC skill's `dispatch_live_station` handler, with no timer tool involved
- **AND** when a phrasing outside the closed vocabulary reaches Gemma and it selects `play_live_radio`, the LLM fallthrough dispatches it through the same `dispatch_live_station` handler

#### Scenario: Out-of-scope utterance takes the no-tool-call path

- **WHEN** the user says "Hey Jarvis, book me a taxi" (a request no registered skill or tool covers)
- **THEN** no closed-vocab skill claims it and Gemma emits no tool call; in particular no timer tool is selected
- **AND** the system prompt carries no out-of-scope refusal rule
- **AND** the orchestrator applies the no-tool-call fallthrough behaviour defined in the speech-understanding capability (the spoken capability-teaching backstop, or silence on a low-confidence wakeword turn)

### Requirement: Starting a timer silences an active chime

When a timer chime is firing (`chime.is_active()`) and the user starts a new timer, the system SHALL silence the chime (`chime.silence()`, which POSTs satellite `/chime/stop`) and SHALL then start the new timer as usual. The spoken start acknowledgement SHALL be unchanged, with no extra phrase. The orchestrator SHALL NOT restore the volume itself. The chime task's restore step un-ducks the radio, so duck and restore stay balanced. When no chime is active, starting a timer SHALL behave exactly as before.

#### Scenario: Starting a timer while the chime rings silences it

- **WHEN** a chime is active
- **AND** the user says "set a 10 minute timer"
- **THEN** the orchestrator calls `chime.silence()`
- **AND** a new 10-minute timer is running
- **AND** the response carries the normal start acknowledgement
- **AND** a ducked radio is restored by the chime task's restore step

#### Scenario: Starting a timer with no chime active is unchanged

- **WHEN** no chime is active
- **AND** the user says "set a 10 minute timer"
- **THEN** no `/chime/stop` is sent
- **AND** the timer starts with the normal acknowledgement
