# device-health

## Purpose

Define a fast, side-effect-free runtime health-check command for deployed Radiobox targets. The checker uses service-local health endpoints and systemd unit state, produces classified output (healthy/degraded/failed), and supports both human and machine-readable output modes.

## Requirements

### Requirement: Fast runtime health-check command
The repository SHALL provide a fast runtime health-check command at `deploy/satellite/health-check.sh` for deployed Radiobox targets. The command SHALL use the currently configured target connection settings, SHALL complete without mutating service state, and SHALL report whether the device is healthy enough for normal use.

#### Scenario: Healthy VM target passes the runtime check
- **WHEN** the configured target is reachable
- **AND** Gluetun, orchestrator, resolver, Piper, and wakeword services are all running with their required health indicators in a healthy state
- **THEN** `deploy/satellite/health-check.sh` reports an overall result of `healthy`
- **AND** the command exits with status `0`

### Requirement: Health-check output is classified and scriptable
The runtime health-check command SHALL classify results as `healthy`, `degraded`, or `failed`. By default, it SHALL print a terse human summary suitable for interactive operator use. When invoked with `--json`, it SHALL emit a machine-readable JSON object containing at least `overall`, `checked_at`, `target`, and `checks` fields. Each entry in `checks` SHALL include at least `status`, `required`, and `message`.

#### Scenario: Default output is a terse human summary
- **WHEN** the health-check command runs without `--json`
- **THEN** it prints a terse human summary of the overall result and the failing or degraded checks
- **AND** it does not require the operator to parse JSON to understand the current device state

#### Scenario: JSON output is available explicitly
- **WHEN** the health-check command runs with `--json`
- **THEN** it emits the machine-readable JSON object for the same health evaluation
- **AND** the JSON includes `overall`, `checked_at`, `target`, and `checks`

#### Scenario: Resolver Tier 2 and Tier 3 readiness is degraded
- **WHEN** the health-check command runs
- **AND** the resolver service is reachable
- **AND** resolver `/health` reports `vpn.connected=false` or `browser.running=false`
- **THEN** the resolver check status is `degraded`
- **AND** the overall result is `degraded`
- **AND** the command exits with status `1`

#### Scenario: Required service is unavailable
- **WHEN** the health-check command runs
- **AND** a required service unit is inactive or its health endpoint is unreachable or malformed
- **THEN** the affected check status is `failed`
- **AND** the overall result is `failed`
- **AND** the command exits with status `2`

#### Scenario: Optional service is intentionally not required
- **WHEN** the health-check command runs
- **AND** the active target configuration does not require a particular service capability
- **THEN** the corresponding check reports `required=false`
- **AND** the corresponding check status is `skipped`
- **AND** the skipped check does not by itself force the overall result to `degraded` or `failed`

### Requirement: Runtime health-check uses service-local indicators only
The runtime health-check command SHALL determine health from service-local health endpoints and non-mutating service-manager state checks. It SHALL use orchestrator `/health`, resolver `/health`, Piper `/health`, wakeword `/health`, and systemd unit state on the target host. It SHALL NOT call mutating playback, resolve, speak, fixture, or provisioning endpoints.

#### Scenario: Health-check remains side-effect free
- **WHEN** the health-check command runs against a healthy target
- **THEN** it performs only loopback health requests and service-state inspection on the target host
- **AND** it does not restart services
- **AND** it does not trigger playback, voice capture, fixture dispatch, or VPN mutation

### Requirement: Health-check runs against the configured deploy target
The runtime health-check command SHALL resolve its target using the same deploy target configuration model as the existing satellite deploy scripts, so the same operator contract can be used against the VM now and the Pi later.

#### Scenario: Laptop-driven VM check uses the configured target abstraction
- **WHEN** the operator runs `deploy/satellite/health-check.sh` from the repository root
- **AND** the active environment identifies a VM target via the existing deploy configuration variables
- **THEN** the command evaluates health on that configured target
- **AND** the returned `target` object identifies the resolved provider and host it checked

### Requirement: Gluetun VPN health is checked
The runtime health-check command SHALL verify Gluetun VPN tunnel readiness by checking systemd unit state, Gluetun's container-local control-server health endpoint (probed via `podman exec`), and kill-switch configuration. When the unit is active but the VPN tunnel cannot be confirmed, the check SHALL report `degraded`.

#### Scenario: Gluetun is healthy with tunnel established
- **WHEN** `radiobox-gluetun.service` is active
- **AND** Gluetun's container-local control-server health endpoint (`GLUETUN_HEALTH_URL`, probed via `podman exec`) answers successfully
- **THEN** the Gluetun check status is `healthy`
- **AND** the check detail reports `tunnel_up: true` and `killswitch_on`, which is true only when the Gluetun env file sets both `GLUETUN_FIREWALL=on` and `FIREWALL=on` (informational; it does not change the status)

#### Scenario: Gluetun is active but tunnel not confirmed
- **WHEN** `radiobox-gluetun.service` is active
- **AND** Gluetun's container-local control-server health endpoint (`GLUETUN_HEALTH_URL`, probed via `podman exec`) does not answer successfully
- **THEN** the Gluetun check status is `degraded`
- **AND** the check detail reports `tunnel_up: false`

### Requirement: Health-check uses systemctl is-active for all services
The runtime health-check command SHALL probe systemd unit state with `systemctl is-active` for all five services (Gluetun, orchestrator, resolver, Piper, wakeword) before attempting any HTTP health check. An inactive or unknown unit state SHALL result in `failed` status for that check.

#### Scenario: Inactive unit reports failed
- **WHEN** a service unit is inactive or unknown
- **THEN** the corresponding check status is `failed`
- **AND** no HTTP health endpoint probe is attempted for that service

### Requirement: Wakeword health uses nested orchestrator object
The runtime health-check command SHALL read the nested `orchestrator` object from the wakeword `/health` response to determine orchestrator reachability from the wakeword service's perspective.

#### Scenario: Wakeword orchestrator reachability is checked
- **WHEN** the health-check command evaluates wakeword health
- **AND** the wakeword `/health` response includes `orchestrator.reachable`
- **THEN** the checker uses that value to determine wakeword-orchestrator degradation
- **AND** the wakeword check detail includes `orchestrator_reachable`