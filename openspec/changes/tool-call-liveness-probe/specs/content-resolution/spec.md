## ADDED Requirements

### Requirement: Tool-call liveness is probed on the same schedule and surfaced on orchestrator health

The orchestrator SHALL run a synthetic tool-call liveness probe on the SAME background schedule as the ranker probe (`RADIOBOX_RANKER_PROBE_INTERVAL_SECS`, after `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS`), and SHALL surface its last outcome in a `tool_call` block of `GET /health` with `status` (`unknown` / `ok` / `degraded`), `last_probe_at` and, when degraded, a `reason`. The probe SHALL exercise the real tool-calling chat RPC used by scoped intent extraction (a fixed utterance and a fixed single-tool list, `think: false`), and SHALL NOT reimplement the request or dispatch the resulting command. A healthy probe is one where a tool call came back whose NAME equals the expected tool; argument values SHALL NOT be asserted. The `ranker` block and its behaviour SHALL be unaffected.

#### Scenario: A healthy tool-call probe reports ok

- **WHEN** the probe runs and the model returns a tool call named `add_to_shopping_list` for the fixed probe utterance
- **THEN** `GET /health` reports `tool_call.status` of `ok` with a `last_probe_at` timestamp and no `reason`
- **AND** an INFO log line containing `tool-call liveness probe ok` is emitted

#### Scenario: An unreachable model is distinguishable from a wrong answer

- **WHEN** the probe cannot reach the inference service
- **THEN** `GET /health` reports `tool_call.status` of `degraded` with a `reason` naming the transport failure
- **AND** the reason is distinguishable from the answered-wrong reasons below

#### Scenario: A model that answers but emits no tool call is degraded as answered-wrong

- **WHEN** the probe runs and the model replies with prose and no tool call, or with a tool call whose name is not the expected tool
- **THEN** `GET /health` reports `tool_call.status` of `degraded` with a `reason` that says the probe answered wrong and names what came back
- **AND** a WARN log line containing `tool-call liveness probe DEGRADED` is emitted

#### Scenario: A probe that has never run reads unknown, not ok

- **WHEN** `GET /health` is polled before the first probe has completed
- **THEN** `tool_call.status` is `unknown` and `last_probe_at` is null

#### Scenario: A health poll never invokes the tool-call probe

- **WHEN** `GET /health` is polled
- **THEN** no tool-calling inference request is issued by the handler
- **AND** the response reflects only the cached outcome of the last background probe

#### Scenario: A degraded tool-call probe is informational only

- **WHEN** the last tool-call probe was degraded
- **THEN** `GET /health` still returns HTTP 200 and the overall health response is not failed by the `tool_call` block
- **AND** the `ranker` block is unchanged in shape and semantics
