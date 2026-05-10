## ADDED Requirements

### Requirement: Pi exposes a dedicated audio sink for the timer chime

The system SHALL configure a dedicated ALSA sink (or equivalent PortAudio device alias) for the timer chime, separate from the canned-ack sink, the Piper TTS sink, and the resolver mpv sink. Per the Pi audio architecture (`project_pi_audio_three_sinks` memory), each playback path needs its own override or it silently falls back to HDMI.

The chime sink SHALL be defined in the Pi's `asound.conf` (baked into the satellite image or rendered by the deploy) and SHALL be addressable by name. The wakeword/satellite container SHALL receive the chime-sink name via env var (e.g. `RADIOBOX_CHIME_DEVICE`) and SHALL use it whenever it plays a chime WAV.

The chime sink SHALL share the same hardware output as the other playback sinks (USB DAC or analogue jack) — they SHALL all mix via dmix to the same physical output. Per `project_alsa_dmix_ipc_namespace`, all containers using shared dmix SHALL run with `--ipc=host` so SysV SHM is shared across containers.

#### Scenario: Chime device env var is rendered into the satellite container

- **WHEN** `make deploy-pi` completes
- **THEN** `/etc/radiobox/wakeword.env` (or equivalent satellite env file) on the Pi contains `RADIOBOX_CHIME_DEVICE=<name>`
- **AND** the value matches an alias defined in the rendered `asound.conf`

#### Scenario: Chime plays through the USB DAC, not HDMI fallback

- **WHEN** the orchestrator triggers a chime via the satellite
- **AND** a USB DAC is the configured audio output
- **THEN** the chime is audible through the USB DAC speakers
- **AND** the chime is NOT audible on the HDMI output
- **AND** `journalctl -u radiobox-wakeword.service` does not contain device-fallback warnings

#### Scenario: Chime sink missing at deploy fails the deploy

- **WHEN** `make deploy-pi` runs against a host whose inventory does not define the chime sink alias
- **THEN** the playbook fails with a clear error during the audio-config phase
- **AND** no satellite restart is attempted

### Requirement: Chime WAV assets are baked into the satellite image

The satellite container image SHALL contain the chime WAV file(s) at a known path (e.g. `/usr/share/radiobox/chimes/`). The image build SHALL include at minimum a single `timer-fire.wav` chime asset. The chime WAV SHALL be selected from a small set of operator-configurable options at deploy time (env var `RADIOBOX_CHIME_FILE`).

#### Scenario: Chime WAV is present in the satellite container

- **WHEN** the satellite container is running on the Pi
- **THEN** `podman exec radiobox-wakeword ls /usr/share/radiobox/chimes/` lists at least one `.wav` file
- **AND** the file referenced by `RADIOBOX_CHIME_FILE` exists at that path
