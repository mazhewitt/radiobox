## MODIFIED Requirements

### Requirement: Timer firing plays a chime that ducks the radio

When a timer reaches zero, the system SHALL trigger a chime via the satellite's dedicated chime audio sink. If radio audio is currently playing, the chime SHALL duck the radio by attenuating the playback volume by approximately 20 dB for the duration of the chime, then restore the original volume. The chime SHALL repeat or loop for at most 60 seconds before auto-silencing if not acknowledged.

When two timers expire within the same poll tick, BOTH SHALL produce fire events (none silently dropped). A fire that arrives while another timer is ringing SHALL be queued (first in, first out) and SHALL ring once the current ring is silenced or auto-ends. Fires SHALL never be dropped. Each ring SHALL run its own duck → chime → (announcement) → restore sequence, so duck and restore stay balanced per ring.

#### Scenario: Same-tick double expiry emits two fire events
- **WHEN** two timers reach zero within the same poller tick
- **THEN** the timer service emits a fire event for each

#### Scenario: Overlapping fire queues behind the current ring
- **WHEN** timer A is ringing
- **AND** timer B reaches zero
- **THEN** B's fire is queued, not dropped
- **AND** when A's ring ends (silenced or auto-silenced after 60 seconds), B rings
- **AND** each ring ducks and restores the radio once, in balanced pairs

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

While a timer chime is actively playing, the orchestrator SHALL interpret Gemma's `playback_control(action="stop")` (the tool selected for bare "stop") as "silence the chime" regardless of whether radio is also playing. The override is implemented as an inline check at the top of `process_resolved_listen` keyed on `chime.is_active()` (true while anything is ringing or queued) — Gemma cannot observe runtime chime state, so the orchestrator owns the override. "Stop" SHALL silence the current ring only: the next queued fire, if any, SHALL then ring straight away. Saying "stop" again silences that ring. Plain "stop" SHALL NOT drain the queue.

While a wake-driven listen window is open over a ring (`/listening/start` while `chime.is_active()`), the fire pipeline SHALL hold: no announcement and no next queued ring SHALL start until the listen resolves (`/listen` completes or `/listening/cancel`), bounded by the listen watchdog. This keeps a single "stop" aimed at the ring the user heard, including on chime backends where the wake-duck already ended that ring (pw-play has no live volume, so a duck silences the remainder).

#### Scenario: Stop during chime silences only the chime
- **WHEN** a chime is playing and the radio is also playing
- **AND** the user says "Hey Jarvis, stop"
- **AND** Gemma resolves the utterance to `playback_control(action="stop")`
- **THEN** the orchestrator detects `chime.is_active()` is true
- **AND** calls `chime.silence()` (which POSTs satellite `/chime/stop`) instead of `resolve::stop()`
- **AND** the response envelope has `tool: "silence_chime"`
- **AND** the radio (if ducked) keeps playing; the chime task's restore step un-ducks it

#### Scenario: Stop with a second fire queued rings the next timer
- **WHEN** timer A is ringing and timer B's fire is queued behind it
- **AND** the user says "Hey Jarvis, stop"
- **THEN** A's ring is silenced
- **AND** B rings straight away
- **AND** a second "stop" silences B, leaving nothing ringing or queued

#### Scenario: Wake during a ring holds the queue until the command resolves
- **WHEN** timer A is ringing and timer B's fire is queued
- **AND** the user says "Hey Jarvis" (the wake-duck may end A's chime)
- **THEN** neither A's announcement nor B's ring starts while the listen window is open
- **AND** when the user's "stop" resolves, A is silenced and does not announce
- **AND** B then rings, so a single "stop" silenced only A

#### Scenario: Stop with no chime stops the radio as today

- **WHEN** no chime is playing
- **AND** radio is playing
- **AND** the user says "Hey Jarvis, stop"
- **THEN** the playback-control stop regex claims the bare "stop" that is left once the wake phrase is stripped, as `playback_control(action="stop")`, with no LLM call
- **AND** the orchestrator skips the chime override and dispatches the existing playback-stop path
- **AND** the timer state is unaffected

### Requirement: Panic verb silences chime, cancels timer, and stops radio in one command

The system SHALL accept "stop everything" / "shut up" / "cancel everything" as a panic verb. Gemma SHALL select the `stop_everything` tool for these utterances. The orchestrator SHALL cancel any running timer, drop any queued timer fires, silence any active chime, and stop radio playback in a single dispatch arm.

#### Scenario: Panic verb during chime and radio

- **WHEN** a chime is firing AND radio is playing AND one or more timers are set
- **AND** the user says "Hey Jarvis, stop everything"
- **THEN** the stop-everything skill's regex claims the utterance as `stop_everything`, with no LLM call
- **AND** the orchestrator's `execute_stop_everything` cancels ALL running timers, then silences the chime, then stops playback
- **AND** the response result carries `cancelled_timer: true` and `cancelled_timer_count`
- **AND** the confirmation seam dispatches the canned WAV `stopped-everything` to the satellite (`POST /play-canned/stopped-everything`)

#### Scenario: Panic verb drops queued fires
- **WHEN** timer A is ringing and timer B's fire is queued
- **AND** the user says "Hey Jarvis, stop everything"
- **THEN** A's ring is silenced
- **AND** B does not ring

### Requirement: Starting a timer silences an active chime

When a timer chime is firing (`chime.is_active()`) and the user starts a new timer, the system SHALL silence the current ring (`chime.silence()`, which POSTs satellite `/chime/stop`) and SHALL then start the new timer as usual. Queued fires are not drained: the next queued fire rings after the current ring is silenced. The spoken start acknowledgement SHALL be unchanged, with no extra phrase. The orchestrator SHALL NOT restore the volume itself. The chime task's restore step un-ducks the radio, so duck and restore stay balanced. When no chime is active, starting a timer SHALL behave exactly as before.

#### Scenario: Starting a timer while the chime rings silences it
- **WHEN** a chime is active
- **AND** the user says "set a 10 minute timer"
- **THEN** the orchestrator calls `chime.silence()`
- **AND** a new 10-minute timer is running
- **AND** the response carries the normal start acknowledgement
- **AND** a ducked radio is restored by the chime task's restore step

#### Scenario: Starting a timer while one rings and another is queued
- **WHEN** timer A is ringing and timer B's fire is queued
- **AND** the user says "set a new 10 minute timer"
- **THEN** A's ring is silenced
- **AND** B rings next
- **AND** the new timer is running

#### Scenario: Starting a timer while a coexisting timer rings adds no announcement
- **WHEN** a timer that coexisted with another is ringing
- **AND** the user says "set a new 10 minute timer"
- **THEN** the ring is silenced
- **AND** the silenced timer's "Your N-minute timer is done." is NOT spoken
- **AND** only the normal start acknowledgement is heard

#### Scenario: Starting a timer with no chime active is unchanged
- **WHEN** no chime is active
- **AND** the user says "set a 10 minute timer"
- **THEN** no `/chime/stop` is sent
- **AND** the timer starts with the normal acknowledgement

## ADDED Requirements

### Requirement: A timer that coexisted with another announces itself after its chime

A timer SHALL be marked as having coexisted when another timer is added while it is pending; both timers carry the mark. When a coexisting timer fires, the system SHALL play the chime and then speak "Your N-minute timer is done." (duration phrased as a compound adjective, e.g. "10-minute", "1-hour-30-minute"; a timer label, once labels exist, replaces the duration) through the confirmation seam, before the radio is restored. A timer that never coexisted SHALL stay chime-only. A ring the user silenced (bare "stop", starting a timer, cancelling, the panic verb) SHALL NOT announce: the user's own turn answers, and the announcement would talk over its acknowledgement. The announcement is best-effort: a TTS failure SHALL NOT break the fire pipeline or stop the next queued fire.

#### Scenario: Two coexisting timers each announce their own duration
- **WHEN** a 1-minute and a 2-minute timer are both pending
- **AND** each fires in turn
- **THEN** each chime is followed by its own announcement ("Your 1-minute timer is done.", then "Your 2-minute timer is done.")
- **AND** each announcement precedes that ring's restore

#### Scenario: A silenced ring does not announce
- **WHEN** a timer that coexisted with another is ringing
- **AND** the user silences it ("stop")
- **THEN** nothing is spoken for that timer

#### Scenario: A failing announcement does not wedge the pipeline
- **WHEN** the announcement for a ring fails
- **THEN** the radio is still restored for that ring
- **AND** the next timer that fires still rings

#### Scenario: A lone timer stays chime-only
- **WHEN** a timer fires that never coexisted with another
- **THEN** the chime plays
- **AND** nothing is spoken

### Requirement: Cancelling one timer never silences another timer's ring

`cancel_timer` SHALL silence the chime only when the timer it addresses is the one ringing. A fired timer has left the timer list, so when "cancel the timer" finds a pending timer, it SHALL cancel that timer and leave the current ring ringing. When no timer is pending and a chime rings, "cancel the timer" SHALL silence the ring as today.

#### Scenario: Cancel pending timer B while A rings
- **WHEN** timer A is ringing and timer B is pending
- **AND** the user says "cancel the timer"
- **THEN** B is cancelled
- **AND** A keeps ringing (no `/chime/stop` is sent)
- **AND** the response carries `silenced_chime: false`
