# voice-timers spec delta: announce+undo confirmation for salvaged `start_timer`

## MODIFIED Requirements

### Requirement: Voice command starts a timer

The system SHALL accept voice utterances of the form "set a [N] [unit] timer" or "set a timer for [N] [unit]", where unit is `second(s)`, `minute(s)`, or `hour(s)`, and SHALL start an in-memory countdown timer of duration N. Gemma SHALL convert the duration phrase to integer seconds and select the `start_timer` tool; the orchestrator SHALL dispatch directly to `TimerService` with no further parsing.

The confirmation the system speaks depends on how the winning `start_timer` tool call was extracted:

- **Structured extraction** (the model returned a structured `tool_calls` entry — the overwhelming majority of turns): the system SHALL play a canned-WAV confirmation ("Timer set for N minutes") for durations covered by the canned set, or a Piper-synthesised fallback otherwise. This confirmation text and canned-WAV selection are unchanged from prior behaviour — there is no additional UX cost on clean input.
- **Low-trust (salvaged) extraction** — the winning `start_timer` tool call was recovered from the model's free-form prose reply instead of a structured `tool_calls` entry (`tool_call.salvaged_from_prose`, e.g. observed on ASR-garbled utterances the skill picker nonetheless classified with high confidence — see the 2026-07-24 incident where "forward wine, 25 minutes." was misrouted to `timer` and salvaged into `start_timer(duration_secs=1500, ...)`): the timer SHALL still arm exactly as it would on the structured path, but the system SHALL speak an announce+undo confirmation instead of the canned/Piper ack — "Started a timer for N minutes — say cancel to undo." — ALWAYS via Piper (no canned WAV exists, or should exist, for this wording, so it stays audibly distinguishable from the trusted-path ack). The undo instruction rides the existing `cancel_timer` voice command; no separate undo mechanism exists or is required. A salvaged `start_timer` SHALL NOT arm without SOME spoken confirmation — silence is never a valid outcome for a state-changing action reached via low-trust extraction.

The system SHALL support up to **4 concurrent timers**. `start_timer` SHALL ADD a timer rather than replace the running one. When a 5th timer is requested at the cap, the system SHALL refuse politely (spoken refusal: "You already have four timers — cancel one first.") and SHALL NOT destroy any running timer implicitly. The at-cap refusal is unaffected by whether the request was salvaged (no timer is armed either way).

#### Scenario: Set a 10 minute timer from voice

- **WHEN** the user says "Hey Jarvis, set a 10 minute timer"
- **AND** no timer is currently running
- **THEN** Gemma transcribes the utterance and emits `start_timer(duration_secs=600, heard_text="set a 10 minute timer")` as a structured tool call
- **AND** the orchestrator records a single Timer with duration=600s and started_at=now via `TimerService::set`
- **AND** the response envelope includes `canned_ack: "timer-set-10-minutes.wav"` for satellite playback

#### Scenario: Second timer adds instead of replacing

- **WHEN** the user says "Hey Jarvis, set a 5 minute timer"
- **AND** a timer is already running with 3 minutes left
- **THEN** a second 5-minute timer starts counting down alongside the first
- **AND** the response envelope carries `canned_ack: "timer-set-5-minutes.wav"`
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
