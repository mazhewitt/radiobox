## MODIFIED Requirements

### Requirement: Piper runs as a Quadlet-managed root-netns container

The system SHALL run Piper as a Podman container managed by a Quadlet source installed at `/etc/containers/systemd/radiobox-piper.container`. The generated service SHALL be named `radiobox-piper.service`, SHALL run in the root network namespace, and SHALL bind its HTTP listener only on root loopback. The canonical deployment automation flow SHALL install that Quadlet source and render `/etc/radiobox/piper.env` from inventory vars and secrets.

#### Scenario: Piper Quadlet is installed and active
- **WHEN** an operator runs `ansible-playbook deploy/ansible/update.yml --limit <host>` successfully
- **THEN** `/etc/containers/systemd/radiobox-piper.container` exists with the canonical repository content
- **AND** `/etc/radiobox/piper.env` exists with the rendered target-specific configuration
- **AND** `systemctl cat radiobox-piper.service` reports Quadlet generator output
- **AND** `systemctl is-active radiobox-piper.service` reports `active`

#### Scenario: Piper is not exposed on the LAN
- **WHEN** the Piper container is running on the target after deployment
- **AND** an operator probes `http://127.0.0.1:${RADIOBOX_TTS_PORT}/health` from the guest
- **THEN** the request succeeds
- **AND** the same endpoint is not reachable from another host on the LAN

### Requirement: Piper container has explicit audio device passthrough

The Piper Quadlet SHALL include `AddDevice=/dev/snd` when ALSA is available so the container can play speech through the device speaker. The service SHALL support `RADIOBOX_TTS_AUDIO_OUT=alsa|null`, and the canonical deployment flow SHALL render that value into `/etc/radiobox/piper.env` based on the target's capabilities.

#### Scenario: ALSA guest configures real audio output
- **WHEN** the target exposes `/dev/snd/controlC0`
- **AND** the deployment automation flow renders `/etc/radiobox/piper.env`
- **THEN** the env file contains `RADIOBOX_TTS_AUDIO_OUT=alsa`
- **AND** `podman inspect radiobox-piper` shows `/dev/snd` passed into the container

#### Scenario: Non-ALSA guest configures null audio output
- **WHEN** the target does not expose `/dev/snd/controlC0`
- **AND** the deployment automation flow renders `/etc/radiobox/piper.env`
- **THEN** the env file contains `RADIOBOX_TTS_AUDIO_OUT=null`
- **AND** synthesis can still be smoke-tested without audible output