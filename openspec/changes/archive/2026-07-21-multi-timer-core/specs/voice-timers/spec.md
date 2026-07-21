# voice-timers delta

## MODIFIED Requirements

### Requirement: Setting a timer

(Only the capacity sentence changes; utterance forms, Gemma conversion,
canned/Piper confirmation are unchanged.)

The system SHALL support up to **4 concurrent timers**. `start_timer` SHALL
ADD a timer rather than replace the running one. When a 5th timer is
requested at the cap, the system SHALL refuse politely (spoken refusal, e.g.
"You already have four timers — cancel one first.") and SHALL NOT destroy
any running timer implicitly.

#### Scenario: Second timer adds instead of replacing

- **WHEN** a timer is running and the user says "set a 5 minute timer"
- **THEN** a second timer starts counting down alongside the first
- **AND** the first timer is unaffected

#### Scenario: Fifth timer at the cap is refused

- **WHEN** four timers are running and the user requests another
- **THEN** the system speaks a refusal naming the cap
- **AND** all four running timers are unaffected

### Requirement: Addressing "the timer" with multiple timers running

Until label-aware utterances ship (multi-timer intent surface), the
single-timer voice commands (`cancel_timer`, `pause_timer`, `resume_timer`,
`extend_timer`, `query_timer`) SHALL address: the only timer when exactly
one is running, otherwise the **most recently set** timer. The timer
service SHALL additionally expose an ambiguity signal
(`Ambiguous { candidates }`) for the future disambiguation dialogue, unused
by the voice surface in this change.

#### Scenario: Bare cancel with two timers cancels the most recent

- **WHEN** two timers are running and the user says "cancel the timer"
- **THEN** the most recently set timer is cancelled
- **AND** the other timer keeps running

### Requirement: Timer state persistence

(Extends the existing requirement; restart-continuation semantics are
unchanged.)

Timer state SHALL persist as a versioned envelope
`{ "version": 2, "timers": [...] }`. On load the orchestrator SHALL also
accept the legacy bare single-`Timer` JSON shape, migrating it to a
single-element collection, so a running timer survives the upgrade deploy.
Load SHALL never crash on unparseable state (existing rule).

#### Scenario: Legacy state file survives the upgrade

- **WHEN** the orchestrator restarts with a v1 (bare `Timer` object) state file on disk
- **THEN** that timer loads as the sole member of the collection and continues counting down

### Requirement: Timer completion chime

(Addition to the existing requirement.)

When two timers expire within the same poll tick, BOTH SHALL produce fire
events (none silently dropped). How overlapping fires are voiced/queued is
the fire-pipeline change's scope (multi-timer part 2); this change
guarantees the events exist.

#### Scenario: Same-tick double expiry emits two fire events

- **WHEN** two timers reach zero within the same poller tick
- **THEN** the timer service emits a fire event for each
