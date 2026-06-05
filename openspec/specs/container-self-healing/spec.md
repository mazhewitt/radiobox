# container-self-healing Specification

## Purpose
TBD - created by archiving change generalise-container-healthchecks. Update Purpose after archive.
## Requirements
### Requirement: First-party HTTP containers carry a liveness healthcheck wired to auto-restart

Every long-running first-party container that exposes an HTTP `/health` endpoint SHALL declare a Podman healthcheck in its Quadlet unit that, on sustained failure, kills the container so systemd's existing `Restart=` policy recovers it without operator intervention. This closes the self-healing loop for processes that wedge while remaining `active (running)`.

The healthcheck stanza SHALL be uniform across services — identical probe shape and timing knobs, differing only in the target port:

- `HealthCmd=curl -fsS --connect-timeout 3 --max-time 10 http://127.0.0.1:<port>/health`
- `HealthInterval=15s`
- `HealthRetries=2`
- `HealthStartPeriod=30s`
- `HealthOnFailure=kill`

This requirement applies to `radiobox-orchestrator` (port 8080), `radiobox-resolver` (port 3000), and `radiobox-piper` (port 8091). The `radiobox-wakeword` unit already satisfies the equivalent requirement under `wake-word-loop`.

#### Scenario: A healthy container reports success

- **WHEN** `podman healthcheck run <unit>` is executed against a running, responsive first-party service
- **THEN** the healthcheck command exits zero and the container's health status is `healthy`

#### Scenario: An unresponsive container is killed and restarted

- **WHEN** a first-party service stops responding to `/health` for `HealthRetries` consecutive probes (e.g. the server PID is stalled)
- **THEN** Podman marks the container unhealthy and kills it (`HealthOnFailure=kill`)
- **AND** systemd restarts the unit per its existing `Restart=on-failure` policy within approximately two probe intervals

#### Scenario: A hung health handler does not freeze the probe

- **WHEN** the `/health` handler itself hangs (e.g. blocked on a wedged subsystem)
- **THEN** the in-command `curl --max-time 10` aborts the probe and reports failure
- **AND** the probe does not block indefinitely, so the health timer continues to fire and the unit cannot remain falsely `healthy`

#### Scenario: Restart storm settles to a failed state

- **WHEN** a service is genuinely unrecoverable and is killed-and-restarted repeatedly
- **THEN** after `StartLimitBurst` restarts within `StartLimitIntervalSec` the unit settles in the `failed` state instead of thrashing
- **AND** that failed state is observable to the operator-pull `device-health` checker

### Requirement: The resolver healthcheck keys off liveness, not degraded dependencies

The resolver healthcheck SHALL probe `/health`, which returns HTTP 200 whenever the server process is alive regardless of VPN or browser readiness (degraded state is carried in the response payload, not the status code). The healthcheck SHALL NOT probe `/status` or otherwise treat a degraded-but-alive resolver as unhealthy, because `/status` returns 503 when the browser is unavailable and the orchestrator already consumes the degraded payload for Tier 2/3 routing.

#### Scenario: VPN-degraded resolver is not restarted

- **WHEN** the resolver is running but its VPN tunnel or headless browser is down (a degraded-but-alive state)
- **THEN** `/health` returns HTTP 200 and the healthcheck passes
- **AND** the resolver container is NOT killed or restarted by the healthcheck

#### Scenario: Dead resolver server is restarted

- **WHEN** the resolver server process is unresponsive on `/health` for `HealthRetries` consecutive probes
- **THEN** the container is marked unhealthy, killed, and restarted by systemd

