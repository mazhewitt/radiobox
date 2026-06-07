## ADDED Requirements

### Requirement: Confident wakeword no-route turns receive spoken feedback

When a `/listen` turn falls through every registered skill and the LLM aggregator produces no tool call (`NoToolCall`), the orchestrator SHALL decide whether to speak a short apology based on the request source and the wake confidence, rather than unconditionally suppressing it for `source=wakeword`.

The orchestrator SHALL speak a short apology through the existing `speak_error()` Piper path (the canonical phrase is "Sorry, I didn't get that." — exact wording MAY be tuned during implementation; no new canned asset SHALL be baked) in all of the following cases:

- the request `source` is not `wakeword` (e.g. CLI or push-to-talk), OR
- `wake_confidence` is absent (older satellite build, or a source that omits it), OR
- `wake_confidence` is present and `>= RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`.

The orchestrator SHALL stay silent (no spoken feedback) only when ALL of the following hold: `source == wakeword`, `wake_confidence` is present, and `wake_confidence < RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`. This preserves quietness on accidental low-confidence wakes.

The threshold SHALL be read from `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`, defaulting to `0.80`.

This requirement applies only to the no-tool-call ("did not pick any tool") fallthrough outcome. It SHALL NOT alter the `stripped_empty` wake-only short-circuit (which keeps its late-boop behaviour and never reaches this decision), the ASR-unreachable error TTS, or any path where a skill produced a tool call.

#### Scenario: Confident wakeword miss speaks an apology

- **WHEN** a `/listen` request arrives with `source=wakeword`, `wake_confidence=0.92`, the transcript has real words beyond the wake phrase, no closed-vocab skill claims it, and the aggregator returns no tool call
- **THEN** the orchestrator speaks "Sorry, I didn't get that." via the Piper `speak_error` path
- **AND** the listen window duck is released

#### Scenario: Low-confidence wakeword miss stays silent

- **WHEN** a `/listen` request arrives with `source=wakeword`, `wake_confidence=0.55` (below the 0.80 default), and the aggregator returns no tool call
- **THEN** the orchestrator speaks nothing
- **AND** the listen window duck is released

#### Scenario: Missing wake_confidence fails open

- **WHEN** a `/listen` request arrives with `source=wakeword`, no `wake_confidence` field, and the aggregator returns no tool call
- **THEN** the orchestrator speaks the apology (fail-open)

#### Scenario: Non-wakeword source always speaks

- **WHEN** a `/listen` request arrives with `source=cli` (or any non-wakeword source) and the aggregator returns no tool call
- **THEN** the orchestrator speaks the apology regardless of any `wake_confidence` value

#### Scenario: Threshold is env-tunable

- **WHEN** `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` is set to `0.95` and a wakeword miss arrives with `wake_confidence=0.90`
- **THEN** the orchestrator stays silent (0.90 < 0.95)

#### Scenario: Tool-call turns are unaffected

- **WHEN** a `/listen` request resolves to a tool call (any skill produces an outcome)
- **THEN** this requirement does not apply and no apology is spoken on the success path
