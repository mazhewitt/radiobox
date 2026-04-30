# wakeword-packaging Specification

## Purpose
TBD - created by archiving change wake-word-mic-loop. Update Purpose after archive.
## Requirements
### Requirement: Wakeword runs as a Podman Quadlet container in root netns

The wakeword service SHALL be packaged as a Podman Quadlet `.container` unit deployed to `/etc/containers/systemd/radiobox-wakeword.container` and SHALL run in root netns (no VPN, no `bbc` netns). On hosts that expose audio hardware the unit SHALL declare device passthrough for `/dev/snd` (and `audio` group membership). On hosts without `/dev/snd` (Lima vz CI), the unit SHALL start cleanly without audio device passthrough — the provisioner is responsible for emitting the appropriate variant. The unit SHALL NOT require LAN access — orchestrator dispatch goes over loopback.

#### Scenario: Quadlet source is installed by the provisioner with audio passthrough on capable hosts

- **WHEN** `deploy/satellite/provision-guest.sh` runs against a host that exposes `/dev/snd` (Pi, UTM, Lima qemu)
- **THEN** `radiobox-wakeword.container` is written to `/etc/containers/systemd/`
- **AND** `systemctl daemon-reload` picks up the generated unit
- **AND** the installed unit declares `Network=host` and `AddDevice=/dev/snd` and `GroupAdd=audio`

#### Scenario: Quadlet source is installed without audio passthrough on null hosts

- **WHEN** `deploy/satellite/provision-guest.sh` runs against a host that exposes no `/dev/snd` (Lima vz CI)
- **THEN** `radiobox-wakeword.container` is written to `/etc/containers/systemd/`
- **AND** the installed unit declares `Network=host` and does NOT declare `AddDevice=/dev/snd`
- **AND** `systemctl start radiobox-wakeword.service` succeeds in fixture mode

#### Scenario: Service binds to a configurable mic device when audio HW is present

- **WHEN** the host exposes `/dev/snd/controlC0` for capture
- **AND** `RADIOBOX_WAKE_CAPTURE_DEVICE=default` (or another configured ALSA device)
- **THEN** the wakeword container can open the configured capture device
- **AND** the container user is in the `audio` group so non-root capture works

### Requirement: Image build and push helper

The repository SHALL provide a `deploy/satellite/build-and-push-wakeword.sh` helper that builds the wakeword container image on the laptop and loads it onto the dev VM, mirroring the build-and-push helpers introduced for the resolver, orchestrator, and Piper images.

#### Scenario: Build helper produces a runnable image

- **WHEN** an operator runs `deploy/satellite/build-and-push-wakeword.sh`
- **THEN** the script builds `localhost/radiobox-wakeword:<tag>` from the wakeword Containerfile
- **AND** transfers the image to the VM via `podman save | ssh vm podman load` (or the established equivalent)
- **AND** restarts `radiobox-wakeword.service` on success

### Requirement: Env-file driven configuration

The wakeword service SHALL read its configuration from `/etc/radiobox/wakeword.env`, written by the provisioner. The env file SHALL include at minimum the orchestrator URL, the wake-word model identifier, the capture window length, the capture device, the input mode (`alsa` or `fixture`), an optional fixture path, an enable/disable flag, and the wake confidence threshold. On hosts that expose `/dev/snd`, switching `RADIOBOX_WAKE_INPUT` from `fixture` to `alsa` and restarting the unit SHALL be sufficient to engage the live capture path — no other config or code change required.

#### Scenario: Provisioner writes a complete env file

- **WHEN** the provisioner runs to install the wakeword unit
- **THEN** `/etc/radiobox/wakeword.env` exists with `RADIOBOX_ORCHESTRATOR_URL`, `RADIOBOX_WAKE_MODEL`, `RADIOBOX_WAKE_CAPTURE_MS`, `RADIOBOX_WAKE_CAPTURE_DEVICE`, `RADIOBOX_WAKE_INPUT`, `RADIOBOX_WAKE_FIXTURE_PATH` (optional), `RADIOBOX_WAKE_ENABLED`, and `RADIOBOX_WAKE_CONFIDENCE` set
- **AND** the Quadlet unit references this env file via `EnvironmentFile=`

#### Scenario: Disabled flag stops the loop without removing the unit

- **WHEN** `RADIOBOX_WAKE_ENABLED=false`
- **AND** `systemctl restart radiobox-wakeword.service`
- **THEN** the service starts but enters an idle state and does not open the capture device
- **AND** does not POST to the orchestrator

#### Scenario: Switching from fixture to live ALSA is a config-only change on capable hosts

- **WHEN** the host exposes `/dev/snd` and the wakeword unit was installed by the slice-9 provisioner
- **AND** an operator edits `/etc/radiobox/wakeword.env` to set `RADIOBOX_WAKE_INPUT=alsa` and a valid `RADIOBOX_WAKE_CAPTURE_DEVICE`
- **AND** runs `systemctl restart radiobox-wakeword.service`
- **THEN** the service opens the configured capture device and enters the continuous detect loop
- **AND** no rebuild, redeploy, or Quadlet edit is required

### Requirement: Verifier covers wakeword presence and round-trip

`deploy/satellite/verify.sh` SHALL gain probes that assert (1) the wakeword Quadlet source is present, (2) `systemctl is-active radiobox-wakeword.service` reports active when enabled, (3) the configured ALSA capture device is visible to the container on hosts that should have one, and (4) a wake produces a successful `/listen` round-trip ending in playback. On hosts that expose `/dev/snd` (Pi, UTM), probe (3) SHALL pass — not skip. On hosts without `/dev/snd` (Lima vz CI), probe (3) SHALL skip cleanly. Probe (4) SHALL run in fixture mode against a real-voice fixture WAV with a production-realistic confidence threshold.

#### Scenario: Verifier flags missing Quadlet source

- **WHEN** `radiobox-wakeword.container` is missing from `/etc/containers/systemd/`
- **AND** `deploy/satellite/verify.sh` runs
- **THEN** the verifier fails the wakeword presence probe with a clear message pointing to the provisioner

#### Scenario: Capture device probe passes on hosts that expose /dev/snd

- **WHEN** `deploy/satellite/verify.sh` runs against a host that exposes `/dev/snd` (UTM, Pi)
- **THEN** the capture device visibility probe asserts a real ALSA capture card is present inside the wakeword container
- **AND** does NOT skip
- **AND** the probe fails loudly if `/dev/snd` is present on the host but the container cannot open it (typically `audio` group misconfiguration)

#### Scenario: Capture device probe skips on hosts with no /dev/snd

- **WHEN** `deploy/satellite/verify.sh` runs against a host that exposes no `/dev/snd` (Lima vz CI)
- **THEN** the capture device visibility probe skips with a clear message
- **AND** does not fail the verifier run

#### Scenario: Fixture round-trip probe ends in resolver playback

- **WHEN** the verifier runs the fixture round-trip probe
- **AND** the orchestrator and resolver are reachable
- **THEN** the wakeword service in fixture mode dispatches a captured WAV to `/listen`
- **AND** the orchestrator returns a successful tool envelope
- **AND** the resolver `/state` reports `playing` for the expected station
- **AND** the configured wake confidence threshold reflects production-realistic detection on a real-voice fixture (no synthesized-speech accommodation)

### Requirement: Coexists with Piper and resolver on the same /dev/snd

The wakeword unit SHALL declare ordering relationships such that it can run concurrently with `radiobox-piper.service` and `radiobox-resolver.service` on the same host without contending for capture (Piper and resolver are playback-only) or requiring exclusive `/dev/snd` access.

#### Scenario: All three audio-touching services run together

- **WHEN** `radiobox-resolver.service`, `radiobox-piper.service`, and `radiobox-wakeword.service` are all active
- **AND** the resolver is playing a station
- **THEN** the wakeword service continues to capture and detect
- **AND** Piper can synthesise a confirmation phrase
- **AND** none of the three services exit due to ALSA contention
