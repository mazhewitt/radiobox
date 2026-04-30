## MODIFIED Requirements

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
