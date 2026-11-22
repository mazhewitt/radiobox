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

The Piper Quadlet SHALL include `AddDevice=/dev/snd` when PipeWire is not enabled for the host, so the container can play speech through the device speaker when ALSA is available. The service SHALL support `RADIOBOX_TTS_AUDIO_OUT=alsa|null`, and `pipewire` when PipeWire is enabled for the host (the Quadlet then mounts the `radiobox-pipewire-socket` volume instead of passing `/dev/snd`).

#### Scenario: ALSA guest configures real audio output

- **WHEN** the guest exposes `/dev/snd/controlC0`
- **AND** PipeWire is not enabled for the host (`pipewire_enabled` is false)
- **AND** the canonical deployment automation writes `/etc/radiobox/piper.env`
- **THEN** the env file contains `RADIOBOX_TTS_AUDIO_OUT=alsa`
- **AND** `podman inspect radiobox-piper` shows `/dev/snd` passed into the container
- **AND** when PipeWire is enabled for the host the env file instead contains `RADIOBOX_TTS_AUDIO_OUT=pipewire`, the Quadlet omits `AddDevice=/dev/snd`, and `podman inspect radiobox-piper` shows the `radiobox-pipewire-socket` volume mounted

#### Scenario: Non-ALSA guest configures null audio output

- **WHEN** the guest does not expose `/dev/snd/controlC0`
- **AND** PipeWire is not enabled for the host (`pipewire_enabled` is false)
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

The verify playbook (`make verify-*`, which runs the verification role and then `deploy/satellite/verify.sh`) SHALL cover Piper with the following probes:
- image presence;
- the Quadlet source and its image ref;
- generated unit activity;
- the loopback `/health` shape;
- the loopback-only listen address;
- the audio-out mode matching the detected host backend;
- the `/dev/snd` passthrough or PipeWire socket mount.

These are state checks and run in the verification role. The `/speak` smoke and its measured latency SHALL run in `verify.sh` only when `RADIOBOX_VERIFY_INVASIVE=1`, because `/speak` plays audio aloud.

#### Scenario: Verifier passes on ALSA guest

- **WHEN** Piper is deployed on a qemu VM or Pi with ALSA available
- **AND** the operator runs `make verify-vm-full` (or `make verify-pi-full`)
- **THEN** the verifier reports PASS for Piper unit health and audio passthrough
- **AND** a short `POST /speak` request completes successfully
- **AND** the verifier prints the measured TTS latency

#### Scenario: Read-only verify does not speak

- **WHEN** the operator runs a bare `make verify-vm` or `make verify-pi`
- **THEN** the Piper state checks run and must pass
- **AND** the `/speak` smoke reports `PASS … skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)`

#### Scenario: Verifier passes on null-audio guest

- **WHEN** Piper is deployed on a guest without ALSA
- **AND** `RADIOBOX_TTS_AUDIO_OUT=null`
- **THEN** the verifier accepts a successful synthesis/null-playback smoke
- **AND** it reports that audible validation was skipped because no ALSA backend is present

### Requirement: Piper container image ships ALSA configuration sufficient to play to USB output devices

The piper container image SHALL ship a default `/etc/asound.conf` (or equivalent ALSA configuration) such that ALSA playback inside the container resolves `default` to a real `hw:` PCM and does not fail with `pcm_dmix.c: unable to open slave` when the host exposes `/dev/snd`. The piper HTTP wrapper SHALL accept an operator-supplied output device override via env var (e.g. `RADIOBOX_TTS_OUTPUT_DEVICE`) and SHALL pass it through to the underlying playback command.

#### Scenario: /speak plays cleanly through the USB output device

- **WHEN** `radiobox-piper.service` is running on a host with `/dev/snd` exposed and `RADIOBOX_TTS_AUDIO_OUT=alsa`
- **AND** the orchestrator (or a manual `curl`) issues `POST /speak` with valid text
- **THEN** the request returns 2xx
- **AND** `journalctl -u radiobox-piper.service` does not contain `pcm_dmix.c: unable to open slave` or equivalent ALSA slave-resolution errors
- **AND** audio is audible on the connected speaker (operator-verified)

#### Scenario: Output device override is honored

- **WHEN** the operator sets `RADIOBOX_TTS_OUTPUT_DEVICE=hw:CARD=C50,DEV=0` in `/etc/radiobox/piper.env`
- **AND** `radiobox-piper.service` restarts and processes a `/speak` request
- **THEN** the playback command targets the override device, not the baked default
- **AND** if the override device is unavailable the service returns a clear 5xx with the device name in the error body

#### Scenario: ALSA config is present in the built image

- **WHEN** the piper container image is built and inspected at runtime
- **THEN** `test -f /etc/asound.conf` inside the container exits 0
- **AND** `aplay -L` inside the container lists at least `default` and a `hw:` entry without referencing host paths
