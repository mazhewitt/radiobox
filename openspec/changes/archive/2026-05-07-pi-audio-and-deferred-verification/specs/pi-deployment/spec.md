## MODIFIED Requirements

### Requirement: USB audio device is passed through to the wakeword and piper containers

The system SHALL detect `/dev/snd` on the Pi at deploy time and configure the wakeword and piper Quadlets to expose it via `AddDevice=/dev/snd` and `GroupAdd=audio`. This SHALL use the existing `image_delivery` role's auto-detection mechanism without additional Pi-specific logic. The wakeword container SHALL be able to open the operator-supplied capture device on startup, and the piper container SHALL be able to play synthesised speech through the operator-supplied output device — neither container SHALL require host-side ALSA configuration to function.

#### Scenario: USB mic visible inside wakeword container

- **WHEN** a USB microphone is plugged into the Pi and the deploy has run
- **THEN** `podman exec radiobox-wakeword arecord -l` lists the USB capture device
- **AND** `podman inspect radiobox-wakeword` shows the `audio` GID in the container's supplementary groups

#### Scenario: Wakeword container opens the configured capture device on startup

- **WHEN** `radiobox-wakeword.service` starts on the Pi with `RADIOBOX_WAKE_CAPTURE_DEVICE` set to the inventory-supplied value
- **THEN** the service reaches its main loop without raising "No input device matching" or equivalent PortAudio enumeration errors
- **AND** `journalctl -u radiobox-wakeword.service` shows openwakeword reporting an open capture stream
- **AND** the service stays active for at least 60 seconds without restart

#### Scenario: Piper container plays synthesised speech through the USB output device

- **WHEN** the orchestrator (or a manual `curl`) issues `POST /speak` to `radiobox-piper` with `RADIOBOX_TTS_AUDIO_OUT=alsa`
- **THEN** the request returns 2xx
- **AND** `journalctl -u radiobox-piper.service` does not contain `pcm_dmix.c: unable to open slave` or equivalent ALSA configuration errors
- **AND** audio is audible on the connected speaker (operator-verified)

#### Scenario: No audio device passthrough on hosts without /dev/snd

- **WHEN** the same playbook runs on a host with no sound hardware (e.g., a CI fixture VM)
- **THEN** the rendered Quadlet contains the `# AddDevice omitted` comment, not an `AddDevice=` line
- **AND** the wakeword container starts but logs a clear warning about absent capture hardware

### Requirement: Operator workflow on the Pi parallels the UTM workflow

The system SHALL provide `make deploy-pi`, `make update-pi`, `make verify-pi`, and `make test-pi-connection` Makefile targets that operate on the Pi exactly the way `make deploy-utm` operates on the UTM. Each Pi target SHALL be a one-line wrapper around `ansible-playbook ... --limit pi`. `make verify-pi` SHALL exit non-zero if the Pi-specific audio loop, idempotency, or post-reboot health checks fail.

#### Scenario: deploy-pi is idempotent

- **WHEN** `make deploy-pi` is run twice in succession with no source changes
- **THEN** the second run's PLAY RECAP shows `changed=0`
- **AND** the running container identities (creation timestamps) are unchanged

#### Scenario: test-pi-connection succeeds without sudo

- **WHEN** `make test-pi-connection` is run and the Pi is reachable
- **THEN** the check exits 0 within 10 seconds without prompting for a password

#### Scenario: verify-pi covers the audio loop end-to-end

- **WHEN** `make verify-pi` runs against a Pi with USB audio attached
- **THEN** the playbook asserts `arecord -l` inside the wakeword container lists the USB device
- **AND** asserts the `audio` GID is present in `podman inspect radiobox-wakeword`
- **AND** issues a `POST /speak` to piper and asserts a 2xx response with no ALSA slave errors in the journal
- **AND** exercises a wake-detection fixture (or scripted intent) and asserts the orchestrator records a span entry through to `voice.intent`
- **AND** the playbook exits 0 only if all four assertions pass

#### Scenario: Containers come back healthy after Pi reboot

- **WHEN** the Pi is rebooted and the boot completes
- **THEN** within 90 seconds, `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword` reports `active` for all six
- **AND** `make verify-pi` from the laptop subsequently exits 0
