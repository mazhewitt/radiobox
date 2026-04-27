## ADDED Requirements

### Requirement: Chromium runtime unit is sourced from a Quadlet `.container` file

The systemd unit that runs the Chromium-in-`bbc` container SHALL have its source-of-truth as `/etc/containers/systemd/radiobox-bbc-chromium.container`. The Quadlet source SHALL generate the existing `radiobox-bbc-chromium.service` unit (same name as in slice 3 so all existing references continue to resolve). The Quadlet source SHALL declare `Network=container:radiobox-gluetun` (the Quadlet equivalent of `--network=container:gluetun`) so the container joins Gluetun's `bbc` network namespace.

#### Scenario: Quadlet source is present and references Gluetun by container name

- **WHEN** `deploy/satellite/setup.sh` has run successfully on the guest
- **THEN** `/etc/containers/systemd/radiobox-bbc-chromium.container` exists
- **AND** the file contains `Network=container:radiobox-gluetun` (or the canonical Quadlet form for joining the Gluetun container's netns)
- **AND** `systemctl cat radiobox-bbc-chromium.service` reports the unit was generated from that Quadlet source

#### Scenario: Generated unit preserves the slice-3 lifecycle semantics

- **WHEN** the generated `radiobox-bbc-chromium.service` is inspected
- **THEN** it carries (via Quadlet directives translating to `[Unit]`/`[Service]`) the equivalent of `BindsTo=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, `Restart=on-failure`
- **AND** it carries an `ExecStartPre=` (or Quadlet-equivalent) that force-removes any prior container with the same name before starting
- **AND** the Gluetun-cycle behaviour described in the slice-3 "Browser process survives Gluetun cycles" requirement is preserved bit-for-bit

#### Scenario: Hand-written legacy `radiobox-bbc-chromium.service` is removed

- **WHEN** `deploy/satellite/setup.sh` has run on a guest where the legacy `/etc/systemd/system/radiobox-bbc-chromium.service` previously existed
- **THEN** the legacy file no longer exists at that path
- **AND** the only unit source for Chromium is the Quadlet `.container` file
