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

### Requirement: The VPN/netns container self-heals via control-server health and recreate

The `radiobox-gluetun` container — which owns the `bbc` network namespace and exposes no first-party HTTP `/health` endpoint — SHALL declare a Podman healthcheck in its Quadlet unit that probes gluetun's internal control-server health port and, on sustained failure, kills the container so systemd's existing `Restart=always` policy recovers it without operator intervention.

Because the `radiobox-gluetun` Quadlet's `ExecStartPre` steps rebuild the `bbc`
netns pin and `podman rm -f` the prior container before each start, the
kill-and-restart path SHALL constitute a full **recreate**. A single recovery
mechanism therefore covers both documented wedge sub-modes — the DNS-through-tunnel
flap and the route-to-server wedge — with no sub-mode detection.

The healthcheck stanza SHALL use:

- `HealthCmd=wget -qO- --timeout=5 http://127.0.0.1:9999/ >/dev/null 2>&1 || exit 1`
- `HealthInterval=30s`
- `HealthRetries=3`
- `HealthStartPeriod=120s`
- `HealthOnFailure=kill`

The longer interval, retry count, and start period (versus the uniform
first-party stanza) are required because OpenVPN reconnect and route setup
legitimately take tens of seconds; a tighter window would recreate a
merely-warming container and storm the shared `bbc` netns.

The restart-storm guard `StartLimitIntervalSec=300s` and `StartLimitBurst=10`
SHALL be declared in the unit's `[Unit]` section, not `[Service]`. systemd only
honours `StartLimitIntervalSec` in `[Unit]`; under `[Service]` it is silently
ignored and the effective interval falls back to the 10s default, which with
`RestartSec=5` can never be exceeded, defeating the guard.

#### Scenario: A healthy gluetun reports success

- **WHEN** `podman healthcheck run radiobox-gluetun` is executed against a running gluetun with a working tunnel
- **THEN** the healthcheck command exits zero and the container's health status is `healthy`
- **AND** `podman healthcheck run radiobox-gluetun` no longer returns exit 125 ("no defined healthcheck")

#### Scenario: A wedged gluetun is recreated, not merely process-restarted

- **WHEN** gluetun is wedged such that its control-server health fails for `HealthRetries` consecutive probes (either the DNS-through-tunnel flap or the route-to-server wedge)
- **THEN** Podman marks the container unhealthy and kills it (`HealthOnFailure=kill`)
- **AND** systemd restarts the unit, re-running its `ExecStartPre` so the `bbc` netns pin is rebuilt and the container is recreated from a clean state
- **AND** the tunnel returns to `vpn.connected=true` with a UK egress without operator action

#### Scenario: A warming gluetun is not killed mid-bring-up

- **WHEN** gluetun has just started and OpenVPN is still completing its initialization and route setup within the `HealthStartPeriod` window
- **THEN** the healthcheck does not mark the container unhealthy
- **AND** the container is not killed or recreated before the start period elapses

#### Scenario: Fast-crash loop backs off instead of thrashing

- **WHEN** gluetun is genuinely unrecoverable, either because the container exits shortly after start or because it keeps failing its healthcheck (e.g. lapsed or revoked credentials), so systemd restarts it repeatedly
- **THEN** systemd's restart backoff (`RestartSec=5`, `RestartSteps=6`, `RestartMaxDelaySec=1h`) grows the delay between restarts geometrically from 5s to a 1h ceiling instead of thrashing the shared `bbc` netns
- **AND** the first retry is still 5s, so an ordinary transient wedge recovers as fast as it would without backoff
- **AND** the unit is NOT capped into `failed`: it keeps retrying at the backed-off cadence and self-heals once the fault clears, with no operator `systemctl reset-failed`
- **AND** `systemctl show radiobox-gluetun -p StartLimitIntervalUSec` reports `5min` (300s), confirming the `[Unit]`-section guard is honoured (not the silently-ignored `[Service]` placement that falls back to 10s)
- **AND** a *running-but-degraded* tunnel (container up, health failing, e.g. a sustained upstream outage) is recreated on the health-driven cadence, throttled by the same backoff, and is intentionally NOT capped by the storm guard, because the tunnel may recover at any time

### Requirement: Gluetun's internal VPN-only restart is disabled in favour of unit-level recovery

The `radiobox-gluetun` environment SHALL set `HEALTH_RESTART_VPN=off` so that
gluetun does not perform its internal OpenVPN-process-only restart, which is
insufficient to clear a wedge and loops indefinitely. Gluetun SHALL still report
health on its control-server port; unit-level recreate (above) owns recovery.

#### Scenario: Gluetun does not enter its internal 7s restart loop

- **WHEN** gluetun's tunnel wedges such that its internal healthcheck fails
- **THEN** gluetun does NOT tear down and reconnect OpenVPN on its own ~7s cadence
- **AND** gluetun continues to report unhealthy on its control-server port until the unit-level healthcheck recreates the container

### Requirement: A gluetun recreate restores the netns-dependent bbc stack unattended

The `radiobox-gluetun` unit SHALL restart its netns-dependent units after it comes up, via an `ExecStartPost` that runs `systemctl start --no-block` for them, so a runtime self-heal restores the full BBC tier and not just gluetun. Those dependents (`radiobox-bbc-netns`, `-bbc-socks`, `-bbc-socks-relay`, `-bbc-chromium`, `-bbc-cdp-relay`, `radiobox-resolver`) `BindsTo` gluetun, so a gluetun recreate stops them — and neither `BindsTo` nor `PartOf` starts them again when gluetun returns, because a systemd auto-restart emits no restart-job for `PartOf` to propagate.

Recovery MUST be ordered — gluetun recreated cleanly first, dependents started
after. `Upholds=` SHALL NOT be used for this: resolver and bbc-chromium run
`Network=container:radiobox-gluetun`, so podman refuses to recreate gluetun while
their containers exist; `Upholds=` re-creates them eagerly during the restart and
deadlocks the recreate (`podman 125: has dependent containers …`), wedging gluetun
in `failed`. `ExecStartPost` (start-after-up) avoids the race because the
dependents are torn down by `BindsTo` before gluetun recreates and only
re-started once it is up.

#### Scenario: Runtime self-heal restores the whole bbc stack, not just gluetun

- **WHEN** gluetun is killed by its healthcheck and recreated at runtime (no operator action, no deploy)
- **THEN** gluetun's `ExecStartPost` starts the netns-dependent units once gluetun is up
- **AND** within the recovery window all of `radiobox-bbc-netns`, `-bbc-socks`, `-bbc-socks-relay`, `-bbc-chromium`, `-bbc-cdp-relay`, and `radiobox-resolver` return to `active`
- **AND** resolver `/health` reports `vpn.connected=true` and `detected_country=GB`
- **AND** gluetun's restart counter increments by exactly one (no recreate storm / `125` deadlock)

### Requirement: Restart-storm guard knobs are honoured from the [Unit] section

Every first-party Quadlet that carries a restart-storm guard SHALL declare both
`StartLimitIntervalSec` and `StartLimitBurst` in the `[Unit]` section of its
canonical source — the `quadlet_install` `*.container.j2` template under
`deploy/ansible/roles/quadlet_install/templates/` — so that the effective
`StartLimitIntervalUSec` equals the intended interval. For first-party units the
intended values SHALL be `StartLimitIntervalSec=300s` and `StartLimitBurst=10`.

Each first-party Quadlet SHALL have exactly one source file in the repository.
A second copy of a unit, however annotated, is not a source of truth: it is not
read by any deploy path, it drifts silently, and an edit made to it ships
nothing.

This matters because systemd reads `StartLimitIntervalSec` only from the `[Unit]`
section; placed in `[Service]` it is silently ignored and the effective value
falls back to `DefaultStartLimitIntervalSec` (10s). `StartLimitBurst` still takes
effect from `[Service]` (legacy compat), so the misplacement is invisible unless
the interval is checked specifically. With an effective 10s interval, burst 10,
and `RestartSec=5s`, a unit restarts at most ~2× per window and can never reach
the burst count — so the "Restart storm settles to a failed state" guarantee is
inoperative.

The deployment SHALL verify the effective value at deploy time: for each guarded
unit, `systemctl show <unit> -p StartLimitIntervalUSec` SHALL equal the intended
interval, so a future regression that moves the knob back to `[Service]` fails the
deploy rather than silently disabling the guard.

#### Scenario: Effective interval matches the intended value

- **WHEN** a guarded first-party unit is deployed and `systemctl show <unit> -p StartLimitIntervalUSec` is read
- **THEN** the reported value equals `300000000` (5 minutes), not the 10s default
- **AND** `StartLimitBurst` reports `10`

#### Scenario: A genuinely unrecoverable unit settles to failed

- **GIVEN** the guard knobs are honoured from `[Unit]` (interval 300s, burst 10)
- **WHEN** a unit is killed-and-restarted faster than it can stay up
- **THEN** after 10 restarts within the 5-minute window the unit settles in the `failed` state instead of thrashing indefinitely
- **AND** that failed state is observable to the operator-pull `device-health` checker

#### Scenario: Misplaced guard fails the deploy

- **WHEN** a Quadlet declares `StartLimitIntervalSec` in `[Service]` instead of `[Unit]`
- **THEN** the deploy-time `StartLimitIntervalUSec` assertion reads the 10s default and exits non-zero
- **AND** the operator is told which unit has the misplaced knob

#### Scenario: A second Quadlet source tree fails the offline gate

- **WHEN** a tracked `*.container`, `*.volume` or `*.network` file exists outside `deploy/ansible/roles/quadlet_install/templates/`
- **THEN** `make test-local` fails, naming the offending tracked path
- **AND** the message states that `quadlet_install/templates/` is the only Quadlet source
