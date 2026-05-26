## MODIFIED Requirements

### Requirement: Pi runs the full Radiobox container stack

The system SHALL deploy the Radiobox container stack on the Pi 5 satellite using the same Ansible roles, Quadlet templates, and arm64 image build pipeline as on the UTM VM. On the Pi, the stack comprises **eight** containers: the seven shared with UTM (gluetun, resolver, bbc-chromium, orchestrator, piper, wakeword, whatsapp) plus the Pi-only `radiobox-audio-tee` container that fans out playback to the XVF3800 (AEC reference) and the Apple USB-C dongle (physical playback). On UTM the stack remains the original seven containers — the audio-tee daemon is conditional-out on UTM because UTM has neither an XVF3800 nor the Apple dongle, and a degenerate single-output daemon there would exercise none of the daemon's load-bearing concerns (two-clock drift, AEC alignment). No Pi-specific container images, roles, or Quadlets SHALL exist; the eighth container's deploy SHALL be gated by a single `audio_tee_enabled` host_var (true on the Pi, default false elsewhere).

#### Scenario: All eight containers active on the Pi

- **WHEN** `make deploy-pi` completes successfully
- **THEN** `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword radiobox-whatsapp radiobox-audio-tee` returns `active` for all eight on the Pi

#### Scenario: Seven containers active on the UTM VM (audio-tee conditional-out)

- **WHEN** `make deploy-utm` completes successfully on a host with `audio_tee_enabled: false`
- **THEN** `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword radiobox-whatsapp` returns `active` for all seven on UTM
- **AND** `systemctl status radiobox-audio-tee.service` reports the unit as `not-found` or `inactive (disabled)` (no audio-tee container on UTM)

#### Scenario: Pi reuses unchanged Ansible roles

- **WHEN** the bootstrap playbook runs against the `pi` host group
- **THEN** the role chain executed is identical to the UTM target (`base_packages`, `podman_systemd`, `gluetun_netns`, `image_delivery`, `env_rendering`, `quadlet_install`, `service_lifecycle`)
- **AND** no role contains a `when: inventory_hostname == 'radiobox-pi'` style branch
- **AND** the audio-tee container is added to the deploy via the same `quadlet_install` role and `image_delivery` source-rev path mapping as the seven shared containers, gated only by `audio_tee_enabled`

### Requirement: USB audio device is passed through to the wakeword and piper containers

The system SHALL detect `/dev/snd` on the Pi at deploy time and configure the wakeword, piper, **and audio-tee** Quadlets to expose it via `AddDevice=/dev/snd` and `GroupAdd=audio`. This SHALL use the existing `image_delivery` role's auto-detection mechanism without additional Pi-specific logic. The wakeword container SHALL be able to open the operator-supplied capture device on startup, the piper container SHALL be able to play synthesised speech through `plug_tee`, and the audio-tee daemon container SHALL be able to open `hw:Loopback,1,0` (capture from the kernel loopback) and the two physical playback devices (`hw:CARD=Dongle`, `hw:CARD=Array`). None of these containers SHALL require host-side ALSA configuration beyond `/etc/asound.conf` and `/etc/modules-load.d/snd-aloop.conf` to function.

#### Scenario: USB mic visible inside wakeword container

- **WHEN** a USB microphone is plugged into the Pi and the deploy has run
- **THEN** `podman exec radiobox-wakeword arecord -l` lists the USB capture device
- **AND** `podman inspect radiobox-wakeword` shows the `audio` GID in the container's supplementary groups

#### Scenario: Wakeword container opens the configured capture device on startup

- **WHEN** `radiobox-wakeword.service` starts on the Pi with `RADIOBOX_WAKE_CAPTURE_DEVICE` set to the inventory-supplied value
- **THEN** the service reaches its main loop without raising "No input device matching" or equivalent PortAudio enumeration errors
- **AND** `journalctl -u radiobox-wakeword.service` shows openwakeword reporting an open capture stream
- **AND** the service stays active for at least 60 seconds without restart

#### Scenario: Piper container plays synthesised speech through plug_tee

- **WHEN** the orchestrator (or a manual `curl`) issues `POST /speak` to `radiobox-piper` with `RADIOBOX_TTS_AUDIO_OUT=alsa` and `RADIOBOX_TTS_AUDIO_DEVICE=plug_tee`
- **THEN** the request returns 2xx
- **AND** `journalctl -u radiobox-piper.service` does not contain `pcm_dmix.c: unable to open slave` or equivalent ALSA configuration errors
- **AND** audio is audible on the A10 (operator-verified)

#### Scenario: audio-tee daemon opens loopback capture and both physical outputs

- **WHEN** `radiobox-audio-tee.service` starts on the Pi
- **THEN** the service reaches its main loop within 5 seconds without raising ALSA "device or resource busy" or "no such device" errors
- **AND** `podman exec radiobox-audio-tee arecord -l` lists `hw:Loopback,1,0`
- **AND** `podman exec radiobox-audio-tee aplay -L | grep -E "hw:CARD=(Dongle|Array)"` lists both physical playback devices
- **AND** the daemon's first structured journald snapshot within 10 seconds shows non-zero `period_us_dongle` and `period_us_xvf`

#### Scenario: No audio device passthrough on hosts without /dev/snd

- **WHEN** the same playbook runs on a host with no sound hardware (e.g., a CI fixture VM)
- **THEN** the rendered Quadlet contains the `# AddDevice omitted` comment, not an `AddDevice=` line
- **AND** the wakeword container starts but logs a clear warning about absent capture hardware
- **AND** the audio-tee container is not deployed (gated off by `audio_tee_enabled: false` on hosts without the requisite hardware)

## ADDED Requirements

### Requirement: snd-aloop kernel module loaded at boot on the Pi

The Pi SHALL have the `snd-aloop` kernel module loaded automatically at boot via `/etc/modules-load.d/snd-aloop.conf` (deployed by the Ansible base role). The module SHALL be loaded with `options snd-aloop index=10` to pin the loopback card's index to a known position regardless of USB device enumeration order. The `radiobox-audio-tee.service` SHALL be ordered (via systemd `After=`) such that it does not attempt to start until the module is loaded.

#### Scenario: snd-aloop loaded after boot

- **WHEN** the Pi has booted and reached `multi-user.target`
- **THEN** `lsmod | grep -E '^snd_aloop'` lists `snd_aloop` as loaded
- **AND** `cat /proc/asound/cards | grep -E '^ ?10 \[Loopback'` returns a match (card at index 10 named `Loopback`)

#### Scenario: Module config persists across reboot

- **WHEN** the Pi is rebooted
- **THEN** `/etc/modules-load.d/snd-aloop.conf` is present with content including `snd-aloop`
- **AND** within 30 seconds of boot reaching `multi-user.target`, `lsmod | grep snd_aloop` returns a match

#### Scenario: audio-tee waits for the module

- **WHEN** the audio-tee service unit is examined
- **THEN** the unit file contains a directive ensuring the snd-aloop module is loaded before service start (e.g. `After=systemd-modules-load.service`, or an explicit `ExecStartPre=/sbin/modprobe -q snd-aloop`)
- **AND** the service does not start before the module has been successfully loaded

### Requirement: Apple USB-C audio dongle is a required hardware peripheral on the Pi

The Pi 5 satellite SHALL operate with the Apple USB-C → 3.5 mm Headphone Jack Adapter (USB VID:PID `05ac:110a`) attached as a physical peripheral, driving the A10 MkII W speaker via the dongle's 3.5 mm output. The XVF3800's own 3.5 mm output SHALL be physically disconnected from the A10's Aux In and SHALL be left floating (the chip's on-chip DAC continues to drive its now-disconnected jack into open air, which is harmless and required to keep `AEC_FAR_EXTGAIN` non-zero per XMOS UG §4.2.6). The deploy verification step SHALL confirm the dongle is enumerated and the udev rule has assigned it the short-id `Dongle`.

#### Scenario: Dongle enumerated with the stable card id at deploy time

- **WHEN** `make verify-pi` runs after a successful `make deploy-pi`
- **THEN** the verify step confirms `cat /proc/asound/cards` contains a card with short-id `Dongle` for USB vendor:product `05ac:110a`
- **AND** the verify step exits 0

#### Scenario: Missing dongle fails verify-pi

- **WHEN** `make verify-pi` runs and the dongle is not enumerated (operator forgot to plug it in, or the powered hub providing PD power is off)
- **THEN** the verify step exits non-zero with a clear error message naming the missing dongle and pointing at the udev rule and the powered-hub power dependency

#### Scenario: XVF3800 jack disconnection check is documented in the deploy README

- **WHEN** an operator reads `deploy/ansible/roles/<audio_tee_role>/README.md`
- **THEN** the file documents that the XVF3800's 3.5 mm jack must be physically disconnected from the A10's Aux In as part of cutover
- **AND** documents that the chip's DAC continues running into open air by design
- **AND** documents the rollback procedure to reconnect the jack if reverting to single-path operation
