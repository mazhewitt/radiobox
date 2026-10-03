## ADDED Requirements

### Requirement: A stale NAS archive raises a provisioned alert

The central log stack SHALL provision, as code, alert rules that fire when the on-disk span archive or wake-clip corpus stops growing: the span exporter SHALL report a heartbeat to the log store every export tick carrying the age of the newest exported span, and rules SHALL fire when that heartbeat is absent for at least 1 hour, when the newest exported span is older than 36 hours, and when the Pi has logged no successful wake-clip upload for 48 hours.

#### Scenario: Exporter hung
- **WHEN** the span exporter stops producing heartbeats for at least 1 hour
- **THEN** the heartbeat-absent rule fires

#### Scenario: Exporter alive but exporting nothing
- **WHEN** heartbeats arrive but report a newest exported span older than 36 hours
- **THEN** the archive-stale rule fires

#### Scenario: Wake clips stopped arriving
- **WHEN** the Pi's wakeword service logs no successful clip upload for 48 hours
- **THEN** the wake-clips rule fires

#### Scenario: Healthy archive does not fire
- **WHEN** heartbeats arrive every tick with a recent newest-span age and clips upload daily
- **THEN** none of the three rules fire, including before the first export (age reported as -1)

#### Scenario: Exporter container reports unhealthy when its loop hangs
- **WHEN** the exporter's per-tick liveness file is older than 15 minutes
- **THEN** the container healthcheck reports unhealthy

#### Scenario: Delivery is alert state until a contact point exists
- **WHEN** any archive-freshness rule fires and the stack has no contact point configured
- **THEN** the firing state is still visible in Grafana, and the absence of a notification channel is not a reason for the rule to be unprovisioned
