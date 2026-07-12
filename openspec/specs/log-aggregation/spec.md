# Capability: Log Aggregation

## Purpose

Ship each radiobox host's full system journal off-box to a central log store on a separate host, so logs survive reboots and source-host storage loss, are attributable per host and unit, and expose structured fields for both human querying and agent-driven SQL analytics — provisioned and verified through the project's existing Ansible/Quadlet deployment model.
## Requirements
### Requirement: Off-box durable log retention

The system SHALL ship the radiobox host's system journal to a central log store on a separate host, so that logs survive both reboot of the source host and loss of the source host's local storage.

#### Scenario: Logs survive a source-host reboot

- **WHEN** a radiobox host reboots after emitting log lines
- **THEN** log lines emitted before the reboot remain queryable from the central store

#### Scenario: Logs are retained independently of source-host storage

- **WHEN** the source host's local journal is rotated, wiped, or its SD card fails
- **THEN** previously shipped log lines remain available in the central store for the configured retention window

### Requirement: Whole-host journal capture with unit attribution

The shipping agent SHALL forward the entire system journal — not only the wakeword service — and SHALL label each log stream with at least its originating host and systemd unit, so logs from any radiobox service (wakeword, orchestrator, resolver, piper, gluetun, host) are distinguishable in the central store.

#### Scenario: A non-wakeword unit's logs are queryable by unit

- **WHEN** an operator queries the central store filtered to a specific unit (e.g. the orchestrator)
- **THEN** only that unit's log lines are returned, attributed to the correct host

### Requirement: Structured fields are queryable

The central store SHALL allow operators to extract and filter on fields embedded in log lines — including wake-detection confidence and `radiobox.span/v1` JSON fields — without requiring changes to the emitting application code.

#### Scenario: Filter wake events by confidence

- **WHEN** an operator queries wake-detection log lines and extracts the confidence value
- **THEN** the operator can filter and graph events by a confidence threshold over a chosen time range

### Requirement: Agent-queryable structured analytics archive

In addition to the human-facing log store, the system SHALL persist structured event records (`radiobox.span/v1` lines) to the central host as typed, machine-queryable data, so that an automated agent can run analytical queries (e.g. group-by, aggregation, threshold bucketing) over named fields using a general query language (SQL), without parsing free text or learning a store-specific log DSL.

#### Scenario: Agent computes a confidence-band breakdown with SQL

- **WHEN** an agent queries the structured archive for wake events over a time range, grouped into confidence bands
- **THEN** it can read `wake_confidence` and related fields as typed columns and aggregate them with plain SQL, without regex-extracting values from log text

### Requirement: Bounded central retention

The central store SHALL retain shipped logs for a configured window (default ~90 days) and SHALL bound its own disk usage so it cannot exhaust the central host's storage.

#### Scenario: Logs older than the retention window are dropped

- **WHEN** a log line is older than the configured retention window
- **THEN** the central store no longer returns it and its storage is reclaimed

### Requirement: Shipping resilience without harming the source host

The shipping agent SHALL tolerate the central store being temporarily unreachable by buffering and retrying, and SHALL NOT crash the source host, fill its disk, or block other services when the central store is down.

#### Scenario: Central store temporarily unreachable

- **WHEN** the central store is unreachable for a bounded period
- **THEN** the shipping agent continues running, buffers within bounded limits, and resumes delivery once the store is reachable again — without exhausting source-host disk

### Requirement: Deployment is managed and verifiable

The shipping agent SHALL be provisioned through the project's existing Ansible/Quadlet deployment model, and deployment SHALL include a verification step that confirms logs are actually reaching the central store.

#### Scenario: Deploy verification confirms end-to-end delivery

- **WHEN** the deployment's verification step runs after provisioning the shipping agent
- **THEN** it confirms the central store is reachable and that a recent log line from the source host is queryable, failing the deploy otherwise

### Requirement: Persistent on-demand ranker failure raises a provisioned alert

The central log stack SHALL evaluate a provisioned alert rule over the shipped
orchestrator `rank_path` outcomes: over a rolling 24-hour window, the rule
SHALL fire when at least 3 LLM-branch outcomes occurred and **all** of them are
failures, where failures are `fallback_deterministic`,
`fallback_low_confidence`, or `llm_invalid`, and LLM-branch outcomes are those
plus `llm_ranked` and `llm_none`. Outcomes that never invoke the LLM
(`deterministic_clear`, `low_confidence`) SHALL NOT count toward either side of
the ratio. The firing alert SHALL be visible to an operator at minimum as an
alert state in Grafana, delivered through the stack's existing notification
path if one is configured; this capability does not require a new notification
channel.

#### Scenario: A dead ranker becomes visible within a day

- **GIVEN** the on-demand ranker's Ollama calls fail on every attempt (e.g. a
  model or endpoint regression)
- **WHEN** 3 or more ambiguous on-demand turns occur within a 24-hour window,
  each logging a failure `rank_path`
- **THEN** the alert rule enters a firing state visible in Grafana

#### Scenario: Healthy operation does not fire

- **WHEN** the 24-hour window contains at least one successful LLM-branch
  outcome (`llm_ranked` or `llm_none`) alongside any failures
- **THEN** the alert rule does not fire

#### Scenario: Low traffic does not false-positive

- **WHEN** fewer than 3 LLM-branch outcomes occur in the 24-hour window, even
  if all of them are failures
- **THEN** the alert rule does not fire

#### Scenario: Deterministic-clear turns are excluded

- **WHEN** the window contains many `deterministic_clear` outcomes and 3
  LLM-branch failures with no LLM-branch successes
- **THEN** the alert rule fires — the deterministic turns neither mask nor
  dilute the failure ratio

### Requirement: Ranking alert rule and visibility are provisioned as code

The alert rule and an accompanying `rank_path` breakdown dashboard panel SHALL
be provisioned declaratively within the central log stack's existing
deployment model (the compose/provisioning tree on the central host), not
hand-created in the Grafana UI, so they survive stack redeploys and are
reviewable in the repository.

#### Scenario: Stack redeploy preserves the alert

- **WHEN** the central log stack is torn down and re-provisioned from the
  repository's deploy tree
- **THEN** the ranking alert rule and dashboard panel exist and evaluate
  without manual UI steps

