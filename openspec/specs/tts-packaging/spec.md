# tts-packaging Specification

## Purpose

Piper TTS is deployed as a containerised service that synthesises and plays spoken responses locally on the device, with ALSA audio passthrough and integration into the provisioning and verification scripts.

## Requirements

### Requirement: Piper runs as a Quadlet-managed root-netns container

The system SHALL run Piper as a Podman container managed by a Quadlet source installed at `/etc/containers/systemd/radiobox-piper.container`. The generated service SHALL be named `radiobox-piper.service`, SHALL run in the root network namespace, and SHALL bind its HTTP listener only on root loopback.

#### Scenario: Piper Quadlet is installed and active

- **WHEN** `ansible-playbook deploy/ansible/bootstrap.yml --limit <host>` has run successfully
- **THEN** `/etc/containers/systemd/radiobox-piper.container` exists with the canonical repository content
- **AND** `systemctl cat radiobox-piper.service` reports Quadlet generator output
- **AND** `systemctl is-active radiobox-piper.service` reports `active`

#### Scenario: Piper is not exposed on the LAN

- **WHEN** the Piper container is running on the guest
- **AND** an operator probes `http://127.0.0.1:${RADIOBOX_TTS_PORT}/health` from the guest
- **THEN** the request succeeds
- **AND** the same endpoint is not reachable from the laptop at `http://<guest-lan-ip>:${RADIOBOX_TTS_PORT}/health`

### Requirement: Piper container has explicit audio device passthrough

The Piper Quadlet SHALL include `AddDevice=/dev/snd` so the container can play speech through the device speaker when ALSA is available. The service SHALL support `RADIOBOX_TTS_AUDIO_OUT=alsa|null`.

#### Scenario: ALSA guest configures real audio output

- **WHEN** the guest exposes `/dev/snd/controlC0`
- **AND** the canonical deployment automation writes `/etc/radiobox/piper.env`
- **THEN** the env file contains `RADIOBOX_TTS_AUDIO_OUT=alsa`
- **AND** `podman inspect radiobox-piper` shows `/dev/snd` passed into the container

#### Scenario: Non-ALSA guest configures null audio output

- **WHEN** the guest does not expose `/dev/snd/controlC0`
- **AND** the canonical deployment automation writes `/etc/radiobox/piper.env`
- **THEN** the env file contains `RADIOBOX_TTS_AUDIO_OUT=null`
- **AND** synthesis can still be smoke-tested without audible output

### Requirement: Piper image includes runtime, wrapper, and default voice

The repository SHALL build a Piper image that contains the Piper runtime, a small HTTP wrapper, and one pinned default English voice model. The image SHALL expose `POST /speak` and `GET /health` and SHALL fail startup if the configured model path is missing.

#### Scenario: Image contains Piper runtime and voice model

- **WHEN** the Ansible image-delivery tasks build or reuse the Piper image
- **THEN** the image contains a runnable Piper binary or equivalent runtime
- **AND** the configured default model file exists at `${PIPER_MODEL_PATH}`
- **AND** `GET /health` reports the selected voice and model path

#### Scenario: Missing model fails fast

- **WHEN** `PIPER_MODEL_PATH` points at a missing file
- **AND** `radiobox-piper.service` starts
- **THEN** the service exits non-zero
- **AND** `journalctl -u radiobox-piper.service` contains a clear missing-model error

### Requirement: TTS deployment is covered by verifier probes

`deploy/satellite/verify.sh` SHALL include probes for Piper image presence, Quadlet source presence, generated unit activity, loopback health, `/dev/snd` passthrough, `/speak` smoke behavior, and measured latency.

#### Scenario: Verifier passes on ALSA guest

- **WHEN** Piper is deployed on a qemu VM or Pi with ALSA available
- **AND** the operator runs `bash deploy/satellite/verify.sh`
- **THEN** the verifier reports PASS for Piper unit health and audio passthrough
- **AND** a short `POST /speak` request completes successfully
- **AND** the verifier prints the measured TTS latency

#### Scenario: Verifier passes on null-audio guest

- **WHEN** Piper is deployed on a guest without ALSA
- **AND** `RADIOBOX_TTS_AUDIO_OUT=null`
- **THEN** the verifier accepts a successful synthesis/null-playback smoke
- **AND** it reports that audible validation was skipped because no ALSA backend is present
