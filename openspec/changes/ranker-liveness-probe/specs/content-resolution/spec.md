## ADDED Requirements

### Requirement: Ranker liveness is probed continuously and surfaced on orchestrator health

The orchestrator SHALL run a synthetic liveness probe of the on-demand LLM ranker on a background schedule independent of user traffic, and SHALL surface its most recent outcome on `GET /health`. The probe SHALL invoke the same ranking call the live resolution path uses, with a fixed candidate list of at least two titles and a query that is unambiguous against that list. It SHALL NOT reimplement any part of the ranking call, SHALL NOT trigger playback, audio output, or a resolver request, and SHALL NOT require a user turn to have occurred.

An outcome carrying a valid in-range candidate index SHALL be reported as healthy. A transport failure, a malformed response, an out-of-range index, and an explicit "no match" on the unambiguous probe query SHALL each be reported as degraded, with a reason that distinguishes them. The probe SHALL NOT require the model to choose a specific index: the range is already validated by the ranking call, and demanding a particular pick would make ordinary model non-determinism read as a failure.

The probe interval SHALL default to 15 minutes and SHALL be overridable by environment variable. The first probe SHALL NOT fire at process start; it SHALL be delayed so a cold start is not competing with the existing startup warm-up work.

This probe complements, and does not replace, the `log-aggregation` capability's 24-hour `rank_path` fallback-rate alert. That alert requires a minimum number of LLM-branch outcomes before it may fire and therefore cannot distinguish a healthy ranker from an absence of on-demand traffic; this probe is traffic-independent and closes exactly that gap.

#### Scenario: A working ranker reports healthy

- **WHEN** the background probe runs and the ranker returns a valid in-range candidate index
- **THEN** the `ranker` block of orchestrator `GET /health` reports the healthy status
- **AND** it carries the timestamp of that probe
- **AND** it carries no degradation reason

#### Scenario: An unreachable ranker reports degraded, not silence

- **WHEN** the background probe runs and every attempt to reach the ranker fails
- **THEN** the `ranker` block reports the degraded status with a reason naming the transport failure
- **AND** it carries the timestamp of that probe

#### Scenario: A responding-but-broken ranker is distinguished from an unreachable one

- **WHEN** the background probe runs and the ranker answers with a malformed response, an out-of-range index, or an explicit "no match"
- **THEN** the `ranker` block reports the degraded status
- **AND** the reason distinguishes the answered-wrong case from a transport failure

#### Scenario: A probe that has never run is not reported as healthy

- **WHEN** orchestrator `GET /health` is requested before the first probe has completed
- **THEN** the `ranker` block reports an unknown status, distinct from both healthy and degraded
- **AND** its last-probe timestamp is null

#### Scenario: The probe does not fire on a health poll

- **WHEN** orchestrator `GET /health` is polled any number of times
- **THEN** no ranking call is issued by the health handler
- **AND** the `ranker` block is served from the cached outcome of the background probe

### Requirement: A degraded ranker MUST NOT fail the orchestrator health response

The `ranker` block of orchestrator `GET /health` SHALL be informational only and SHALL NOT flip the overall response status. A ranker degradation is not an orchestrator liveness failure: on-demand resolution degrades to the deterministic fallback path and the orchestrator keeps serving. Because orchestrator `/health` drives the container healthcheck's kill-and-restart policy, failing the response on a degraded ranker would turn an Ollama outage into an orchestrator restart storm — strictly worse than the silent wrong-programme behaviour the probe exists to detect.

For the same reason, the health handler SHALL read the probe outcome from in-memory state only. It SHALL NOT await a probe and SHALL NOT perform network I/O of its own to populate the block, so the block cannot threaten the health endpoint's latency budget.

#### Scenario: Degraded ranker leaves the health response successful

- **WHEN** the last probe was degraded
- **AND** orchestrator `GET /health` is requested
- **THEN** the endpoint returns its normal success response
- **AND** the `ranker` block reports the degraded status and its reason
- **AND** every other health block is unaffected
