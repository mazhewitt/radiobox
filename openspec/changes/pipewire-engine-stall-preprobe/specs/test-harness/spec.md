## ADDED Requirements

### Requirement: The dev-VM stage heals a stalled PipeWire engine once, loudly

Before the verify playbook, the VM stage of `make test-all` SHALL run the silent `pw-play` engine-liveness probe itself (not via a result passed out of `verify`). On an engine stall it SHALL capture read-only diagnostics first, then, on the dev VM only, restart `radiobox-pipewire`, `radiobox-piper`, `radiobox-resolver` and `radiobox-wakeword` in that order and re-run the probe once. It restarts services inside the guest only and SHALL NOT manage the VM lifecycle. On any host that is not the dev VM it SHALL restart nothing and fail with the named cause.

#### Scenario: Stall on the dev VM is healed and the run continues
- **WHEN** the probe stalls on the dev VM and the re-probe after the restarts succeeds
- **THEN** the harness prints `⚠ HEALED: PipeWire engine stall — restarted (diagnostics: <path>)`, appends a timestamped line to `/var/lib/radiobox/pipewire-stall-heals.log`, and continues the run

#### Scenario: Stall that survives the restart is red
- **WHEN** the probe stalls on the dev VM and the re-probe still stalls (or returns no result)
- **THEN** the VM stage fails with `PipeWire engine stall (environment, not code)` as the named cause and prints no HEALED line

#### Scenario: Non-VM host is never restarted
- **WHEN** the probe stalls on a host that is not the dev VM
- **THEN** the harness captures diagnostics, restarts nothing, and fails with the named cause

#### Scenario: Healthy engine is a no-op
- **WHEN** the probe completes
- **THEN** nothing is restarted and nothing is logged

#### Scenario: No probe result is never healthy
- **WHEN** the probe returns no result (ssh or podman transport failure) or an unexpected exit code
- **THEN** the VM stage fails with a named cause and restarts nothing
