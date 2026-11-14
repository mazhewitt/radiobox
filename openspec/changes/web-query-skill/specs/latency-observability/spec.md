## ADDED Requirements

### Requirement: Web-query stage span

The orchestrator SHALL emit an `orch.web_query` span covering each Gemini API call made by the `web_query` skill, bounded by its 6-second client timeout. `ok` SHALL be `true` only when an answer was spoken from the response. `attrs.failure` SHALL be one of `none`, `no_key`, `timeout`, `quota`, `http`, `network`, `malformed`, `empty`; `attrs.model` records the configured model; `attrs.answer_len` is an integer character count of the spoken answer; `attrs.route` is `picker` or `aggregator`. The stage name carries the `orch.` component prefix like every other orchestrator stage, so it is usable verbatim as a span name. Per the bounded-scalars rule, `attrs` MUST NOT contain the transcript, the question, or the answer text.

#### Scenario: Successful web query emits a span without text

- **WHEN** a `web_query` call succeeds
- **THEN** an `orch.web_query` span is emitted with `ok=true`, `attrs.failure="none"` and `dur_ms` reflecting the call
- **AND** `attrs` contains no transcript or answer text

#### Scenario: Timed-out web query records its failure class

- **WHEN** a `web_query` call exceeds 6 seconds
- **THEN** an `orch.web_query` span is emitted with `ok=false` and `attrs.failure="timeout"`
