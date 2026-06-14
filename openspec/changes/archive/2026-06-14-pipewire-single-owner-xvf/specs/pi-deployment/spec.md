## ADDED Requirements

### Requirement: Provisioning makes the container the exclusive owner of the XVF3800

On hosts where the XVF3800 is present (`lsusb -d 2886:001a` succeeds and `xvf3800_init_enabled`), deployment SHALL guarantee that the `radiobox-pipewire` container is the **sole** owner of the XVF3800 sound card by neutralizing the host login-session PipeWire stack. The deployment SHALL mask, for the service user, the units `pipewire.service`, `pipewire-pulse.service`, `wireplumber.service`, `pipewire.socket`, and `pipewire-pulse.socket` — the `.socket` units included, so socket-activation cannot revive the daemon. The neutralization SHALL be idempotent across deploys and SHALL persist across reboot. It SHALL be gated on XVF presence (not on host name), so hosts without the device — including the dev VM — are unaffected.

#### Scenario: Host-session PipeWire is masked after deploy on the Pi

- **WHEN** the deploy completes on a host with the XVF3800 present
- **THEN** for the service user, `systemctl --user is-enabled pipewire.service pipewire-pulse.service wireplumber.service pipewire.socket pipewire-pulse.socket` reports `masked` for every unit
- **AND** no host-session `pipewire`/`wireplumber` process is holding the XVF card

#### Scenario: Only the container PipeWire holds the XVF card

- **WHEN** the stack is up after deploy and the holders of the XVF control device (`/dev/snd/controlC<n>` for the dynamically-resolved "Array" card index) are inspected
- **THEN** the only holder is the `radiobox-pipewire` container's PipeWire/WirePlumber (running as root, the rootful container UID)
- **AND** no process owned by the service-user UID holds the XVF control device or the XVF playback PCM

#### Scenario: Re-running the deploy is a no-op for the masking

- **WHEN** the deploy is run a second time against the same Pi
- **THEN** the masking tasks report no change (the mask symlinks already exist)
- **AND** the host-session PipeWire remains masked

#### Scenario: Hosts without the XVF are unaffected

- **WHEN** the deploy runs against a host with no XVF3800 (e.g. the dev VM)
- **THEN** no host-session PipeWire units are masked on that host
- **AND** the masking tasks short-circuit on the XVF-absent fact

<!--
  DEFERRED: "The audio engine self-heals after an XVF re-enumeration" (the udev
  self-heal, design D4) is NOT part of this change. Resolving its open question
  (whether producers must cascade-restart with the engine) requires a
  destabilizing live-Pi measurement and the live evidence is that producers hang
  after an engine restart. It is split to .scratch/xvf-udev-self-heal-producer-resync/
  and will be added by that follow-up once the producer re-sync is made reliable.
  Masking (above) removes the *contention* cause of re-enumeration wedges; the
  contention-free self-wedge auto-heal is the deferred part.
-->

### Requirement: Deploy verification fails on XVF ownership contention

The verification step SHALL assert single-ownership of the XVF3800 on hosts where it is present: that the host-session PipeWire units are `masked` for the service user, and that no service-user process holds the XVF control device (`/dev/snd/controlC<n>` for the resolved "Array" card index) or its PCM nodes. Verification SHALL fail loudly if either condition is violated, rather than allowing a silent regression to kitchen-audio loss.

#### Scenario: Verification passes when the container is the sole owner

- **WHEN** verification runs on a correctly-provisioned Pi
- **THEN** it confirms the host-session PipeWire units are `masked` and only the container holds the XVF card
- **AND** the verification step reports success

#### Scenario: Verification fails when host contention reappears

- **WHEN** a host-session PipeWire has re-claimed the XVF (e.g. masking was undone) and verification runs
- **THEN** the verification step exits non-zero
- **AND** it identifies the contending service-user process (PID + command) holding the XVF control device
