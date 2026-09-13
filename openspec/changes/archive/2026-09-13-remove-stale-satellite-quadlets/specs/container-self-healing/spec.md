## MODIFIED Requirements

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
