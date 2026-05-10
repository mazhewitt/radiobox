## ADDED Requirements

### Requirement: Gemma exposes atomic timer tools

The orchestrator SHALL register seven atomic timer tools in the Gemma function-calling surface alongside the existing playback tools, defined in `radiobox-common::tool_schemas`:

- `start_timer(duration_secs: integer ≥ 1, heard_text: string)`
- `cancel_timer(heard_text: string)`
- `pause_timer(heard_text: string)`
- `resume_timer(heard_text: string)`
- `extend_timer(delta_secs: integer ≥ 1, heard_text: string)`
- `query_timer(heard_text: string)`
- `stop_everything(heard_text: string)`

Gemma SHALL convert natural-language duration phrases (e.g. "ten minutes", "twenty-five minute timer", "an hour and a half", "thirty seconds") to total integer seconds in `duration_secs` / `delta_secs` directly. The orchestrator SHALL trust the converted value; no further string parsing of duration words SHALL happen on the Rust side.

The system prompt SHALL include explicit examples for each tool plus disambiguation rules covering bare `stop` / `pause` / `resume` (which MUST route to `playback_control`, not the timer tools).

#### Scenario: Set-timer phrase reaches Gemma and produces a tool call

- **WHEN** the user says "set a 10 minute timer" via `/listen` or `/say`
- **THEN** Gemma transcribes the utterance and selects the `start_timer` tool
- **AND** Gemma populates `duration_secs: 600` and `heard_text: "set a 10 minute timer"`
- **AND** the orchestrator's `tool_call_to_command` parser produces `Command::StartTimer { duration_secs: 600, heard_text: ... }`

#### Scenario: Word-form duration is converted by Gemma

- **WHEN** the user says "set a twenty-five minute timer"
- **THEN** Gemma emits `start_timer(duration_secs=1500, heard_text="set a twenty-five minute timer")`
- **AND** the orchestrator dispatches a 25-minute (1500-second) timer

#### Scenario: Bare `stop` is NOT a timer tool

- **WHEN** the user says "stop" with no chime firing
- **THEN** Gemma selects `playback_control(action="stop")`, NOT `cancel_timer` or `stop_everything`
- **AND** the orchestrator dispatches the existing radio-stop behaviour

### Requirement: Orchestrator dispatches timer tool calls directly to TimerService

For each timer tool returned by Gemma, the orchestrator's `execute_voice_resolved_command` SHALL invoke the corresponding `TimerService` method (set / cancel / pause / resume / extend / snapshot) and return a JSON envelope carrying the canned-WAV filename or a Piper fallback phrase. No intermediate parser, classifier, or override layer SHALL sit between Gemma's tool choice and the `TimerService` call.

#### Scenario: Cancel-timer dispatch path

- **WHEN** Gemma emits `cancel_timer(heard_text="cancel the timer")` and a timer is running
- **THEN** the orchestrator calls `TimerService::cancel()` returning the prior `Timer`
- **AND** the response envelope has `tool: "cancel_timer"`, `result.command: "cancel_timer"`, `result.had_timer: true`, `result.canned_ack: "timer-cancelled.wav"`

#### Scenario: Cancel-timer with no running timer

- **WHEN** Gemma emits `cancel_timer` and no timer is running
- **THEN** the orchestrator calls `TimerService::cancel()` returning `None`
- **AND** the response envelope has `result.had_timer: false`, `result.canned_ack: "no-timer-running.wav"`

### Requirement: Chime context override on bare playback-stop while chime is firing

While a timer chime is actively playing, the orchestrator SHALL intercept `Command::PlaybackControl(Stop)` (the tool Gemma selects for bare "stop") at the top of `process_resolved_listen` and dispatch it as a chime silence instead of a radio stop. This SHALL be a single inline check keyed on `chime.is_active()`; outside chime context, bare `stop` SHALL retain its today-behaviour and stop radio playback.

This override exists because Gemma cannot observe runtime chime state. The orchestrator owns the state, so the orchestrator owns the override.

#### Scenario: Stop during chime silences only the chime

- **WHEN** a chime is playing
- **AND** Gemma resolves the user's "stop" to `playback_control(action="stop")`
- **THEN** the orchestrator detects `chime.is_active()` is true
- **AND** calls `chime.silence()` instead of `resolve::stop()`
- **AND** returns a response with `tool: "silence_chime"`
- **AND** the radio (if ducked) stays ducked until the chime task's restore step runs

#### Scenario: Stop with no chime stops the radio

- **WHEN** no chime is playing
- **AND** Gemma resolves the user's "stop" to `playback_control(action="stop")`
- **THEN** the orchestrator skips the chime override and dispatches the existing playback-stop path

### Requirement: Refusal-resistance is the prompt's responsibility, not a separate pre-parser

The orchestrator SHALL NOT carry a deterministic Rust pre-parser as a fallback for cases where Gemma refuses or selects the wrong tool. Refusal and tool-selection accuracy SHALL be addressed via the Gemma system prompt and (when needed) prompt-tuning. Per `feedback_no_overengineering`, a second dispatch path is rejected unless and until concrete refusal data justifies it.

The system prompt SHALL include a "NEVER refuse" instruction for timer-shaped utterances and explicit conversion examples for natural-language durations, so that the LLM has unambiguous guidance for the closed-form timer surface.

#### Scenario: Wrong tool from Gemma surfaces as a wrong action, not a deterministic miss

- **WHEN** Gemma misroutes "set a timer for 10 minutes" to `play_audio(name="set a timer for 10 minutes")` (hypothetical regression)
- **THEN** the orchestrator dispatches play_audio per the existing handler — no special timer-fallback wiring fires
- **AND** the operator's response is a prompt fix in `radiobox-voice/src/lib.rs::SYSTEM_PROMPT`, NOT a code change in the dispatch path
