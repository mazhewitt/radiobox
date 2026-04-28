## MODIFIED Requirements

### Requirement: Selectable playback target

The orchestrator SHALL support choosing where a resolved stream is played, via the `RADIOBOX_PLAYBACK_TARGET` environment variable with the values `local`, `vm`, or `dry_run`. Any other value MUST be rejected at config load.

The orchestrator container's default env file (`/etc/radiobox/orchestrator.env`) SHALL set `RADIOBOX_PLAYBACK_TARGET=dry_run`. The `local` target is documented as unreachable from the orchestrator container (it requires a host-local mpv and host-local SOCKS proxy that the container does not have); operators who want audible dev playback SHALL use `RADIOBOX_PLAYBACK_TARGET=vm` to drive the VM's mpv via the existing `VmMpv` path.

#### Scenario: Container default target preserves dev iteration without audio

- **WHEN** the orchestrator container starts with the canonical env file (no operator override)
- **THEN** `RADIOBOX_PLAYBACK_TARGET` resolves to `dry_run`
- **AND** the orchestrator HEAD-checks resolved URLs and reports success without invoking mpv
- **AND** `/health` reports the active playback target in its response body

#### Scenario: Operator opts into VM mpv for audible playback

- **WHEN** an operator sets `RADIOBOX_PLAYBACK_TARGET=vm` in `/etc/radiobox/orchestrator.env` and restarts `radiobox-orchestrator.service`
- **AND** the orchestrator resolves a Tier 1 or Tier 2 stream
- **THEN** the orchestrator uses the `VmMpv` target to play the stream on the VM's ALSA sink
- **AND** emits no warning about missing target configuration

#### Scenario: Local target is rejected from inside the container

- **WHEN** the orchestrator container starts with `RADIOBOX_PLAYBACK_TARGET=local`
- **THEN** `Config::from_env` either rejects the combination at startup with a clear error pointing the operator at `dry_run` or `vm`
- **OR** accepts the value but `LocalMpv` invocations fail with a remedial message naming `mpv` not on `$PATH` or the SOCKS proxy not reachable

#### Scenario: Dry-run target never plays audio

- **WHEN** `RADIOBOX_PLAYBACK_TARGET=dry_run`
- **AND** the orchestrator resolves a Tier 1 or Tier 2 stream
- **THEN** the orchestrator performs a `HEAD` request against the stream URL
- **AND** returns success if the response is 200, 206, 301, or 302
- **AND** returns success for 403 **only** when a SOCKS proxy is configured (indicating UK geo-gating that `LocalMpv` would proxy through)
- **AND** never invokes mpv

#### Scenario: Unknown target value is rejected

- **WHEN** `RADIOBOX_PLAYBACK_TARGET` is set to a value other than `local`, `vm`, or `dry_run`
- **THEN** `Config::from_env` returns an error naming the valid values

#### Scenario: Laptop CLI does not select a playback target

- **WHEN** the laptop CLI invokes `radiobox play radio4` against a remote orchestrator
- **THEN** the laptop CLI does not read or honour `RADIOBOX_PLAYBACK_TARGET` from the laptop's environment
- **AND** the playback target used is the orchestrator container's configured target
- **AND** the response surfaces the active target so the operator knows whether audio was produced
