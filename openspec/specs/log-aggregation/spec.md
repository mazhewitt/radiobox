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
