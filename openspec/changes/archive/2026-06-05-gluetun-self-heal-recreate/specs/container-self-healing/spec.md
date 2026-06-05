## ADDED Requirements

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

#### Scenario: Fast-crash loop settles to a failed state

- **WHEN** gluetun is genuinely unrecoverable in a way that makes the container exit shortly after start (e.g. revoked credentials), so systemd restarts it on the `RestartSec` cadence
- **THEN** after `StartLimitBurst` restarts within the `[Unit]`-section `StartLimitIntervalSec` (300s) the unit settles in the `failed` state instead of thrashing the shared `bbc` netns
- **AND** `systemctl show radiobox-gluetun -p StartLimitIntervalUSec` reports `5min` (300s), confirming the directive is honoured (not the silently-ignored `[Service]` placement that falls back to 10s)
- **AND** that failed state is observable to the operator-pull `device-health` checker
- **AND** a *running-but-degraded* tunnel (container up, health failing — e.g. a sustained upstream outage) is recreated on the slow health-driven cadence and is intentionally NOT capped by the storm guard, because the tunnel may recover at any time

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
