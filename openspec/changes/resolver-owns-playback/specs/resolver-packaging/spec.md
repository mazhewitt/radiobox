## ADDED Requirements

### Requirement: Resolver image bundles mpv

The resolver image SHALL include the `mpv` binary on `$PATH`. The Containerfile SHALL install it via the distribution's package manager (`apt-get install -y mpv` for the bookworm-slim base) and SHALL fail the build if `mpv --version` returns non-zero in the final stage. The bundled mpv version SHALL be documented in the Containerfile comment header.

#### Scenario: Image build verifies mpv is on PATH

- **WHEN** `deploy/satellite/build-and-push-resolver.sh` runs
- **THEN** an intermediate build step runs `mpv --version` inside the runtime stage
- **AND** the build fails if the command exits non-zero or the binary is missing
- **AND** the resulting image runs `command -v mpv` to a non-empty path

#### Scenario: Image size delta from mpv is documented

- **WHEN** an operator inspects the image with `podman image inspect`
- **THEN** the compressed size has grown relative to the slice-6 image by the documented mpv-package delta (~30–60MB)
- **AND** the change is recorded in the Containerfile's leading comment block

### Requirement: Resolver Quadlet exposes /dev/snd to the container

The resolver Quadlet (`deploy/satellite/quadlets/radiobox-resolver.container`) SHALL declare `AddDevice=/dev/snd` so mpv inside the resolver process can drive the host's ALSA sink (when one exists). The provisioner SHALL render this directive into the deployed unit on every guest.

#### Scenario: Quadlet source declares /dev/snd passthrough

- **WHEN** an operator inspects `/etc/containers/systemd/radiobox-resolver.container` after `deploy/satellite/setup.sh`
- **THEN** the file contains an `AddDevice=/dev/snd` directive
- **AND** running `podman inspect radiobox-resolver --format '{{.HostConfig.Devices}}'` lists `/dev/snd`

#### Scenario: Resolver container can list /dev/snd entries (when host has them)

- **WHEN** the host has `/dev/snd/*` entries
- **AND** an operator runs `podman exec radiobox-resolver ls /dev/snd`
- **THEN** the listing inside the container matches the host's

#### Scenario: Resolver container starts even when host has no /dev/snd

- **WHEN** the host is a multipass guest with no audio hardware (no `/dev/snd`)
- **AND** the resolver Quadlet still declares `AddDevice=/dev/snd`
- **THEN** Podman tolerates the missing device (or the provisioner conditionalises the directive based on host inspection)
- **AND** the resolver container starts successfully
- **AND** mpv operates correctly with `RADIOBOX_AUDIO_OUT=null`

### Requirement: Resolver env file declares the audio-output knob

`/etc/radiobox/resolver.env` SHALL include a `RADIOBOX_AUDIO_OUT` line. The provisioner SHALL set its value per environment: `null` on the dev VM (per the slice-7 spike default) and `alsa` on Pi (slice 10). The resolver SHALL read this value and pass it through to mpv via `--ao=<value>`.

#### Scenario: Provisioner writes the audio-out env on the dev VM

- **WHEN** `deploy/satellite/setup.sh` runs against the dev VM
- **THEN** `/etc/radiobox/resolver.env` contains `RADIOBOX_AUDIO_OUT=null` (the slice-7 default for the dev VM)
- **AND** restarting the resolver picks up the value without a rebuild

#### Scenario: Operator can override the audio-out knob

- **WHEN** an operator edits `/etc/radiobox/resolver.env` to set `RADIOBOX_AUDIO_OUT=alsa` and restarts the resolver
- **AND** the host has a working ALSA device
- **THEN** mpv produces audio through ALSA on the next `POST /play`

### Requirement: Verifier covers the playback surface

`deploy/satellite/verify.sh` SHALL include probes that assert (a) mpv is present in the resolver image, (b) `/dev/snd` is mounted into the resolver container, (c) `POST /play { kind: "live_radio", name: "radio4" }` returns HTTP 200 with `state: "playing"` and no `stream_url` field, (d) `GET /state` after `/play` reports `state: "playing"`, (e) `POST /pause` transitions state to `paused`, and (f) `POST /stop` transitions state to `idle`.

#### Scenario: Verifier passes after a successful provision

- **WHEN** `deploy/satellite/setup.sh` completes against the dev VM
- **AND** the operator runs `bash deploy/satellite/verify.sh`
- **THEN** all six playback probes report PASS

#### Scenario: Verifier fails when mpv is missing from the image

- **WHEN** the resolver image was built without mpv (regression)
- **AND** the operator runs `bash deploy/satellite/verify.sh`
- **THEN** the probe asserting `podman exec radiobox-resolver command -v mpv` fails
- **AND** the failure message points at `resolver/Containerfile`

#### Scenario: Verifier fails when /play returns a stream_url

- **WHEN** a regression causes `/play` to expose `stream_url` in its response body
- **THEN** the verifier's `/play` probe fails on the no-`stream_url` assertion
- **AND** the failure message names the regression
