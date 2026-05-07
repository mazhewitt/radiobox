# wakeword-packaging Specification

## Purpose
Defines the packaging requirements for the wakeword container image, including the earcon audio asset.
## Requirements
### Requirement: Satellite container image includes earcon audio asset

The wakeword container image SHALL include a short earcon WAV file (`boop.wav`) bundled at the runtime path `/opt/radiobox/assets/boop.wav`. The earcon SHALL be a short (~250 ms) mono 16 kHz 16-bit PCM WAV suitable for playback via `sounddevice`. The asset SHALL be available at runtime without any network fetch. The runtime path SHALL be exposed in the wakeword module as a constant so tests can reference it.

#### Scenario: Earcon plays on wake detection

- **WHEN** the wakeword service detects a wake word above threshold (in `alsa` mode)
- **AND** the service receives a successful response from `/listening/start`
- **THEN** the service plays `/opt/radiobox/assets/boop.wav` via `sounddevice`
- **AND** the earcon is audible on the configured audio output device
- **AND** the service blocks until the earcon finishes playing before opening the capture window

#### Scenario: Earcon asset is present in the built container image at the runtime path

- **WHEN** the wakeword container image is built and inspected at runtime
- **THEN** running `test -f /opt/radiobox/assets/boop.wav` inside the container exits 0
- **AND** the file is a valid mono 16 kHz 16-bit PCM WAV (verifiable via `file` or by parsing the WAV header)
- **AND** the file size is under 32 KiB (sanity bound for a ~250 ms 16 kHz mono PCM clip)
- **AND** no runtime network request is needed to access it

#### Scenario: Earcon path constant is importable for tests

- **WHEN** a test imports the wakeword module
- **THEN** an `EARCON_PATH` (or equivalently named) constant is exposed
- **AND** the constant equals `/opt/radiobox/assets/boop.wav` (the production runtime path)
- **AND** tests can monkeypatch the constant to point at a fixture earcon for local CI runs

### Requirement: Wakeword container image ships ALSA configuration sufficient to open USB capture devices

The wakeword container image SHALL ship a default `/etc/asound.conf` defining named PCM aliases (e.g. `hw_C50`, `plug_C50` for the Jabra Chat 50) such that PortAudio inside the container enumerates the USB capture device by alias name without requiring a host-side `/etc/asound.conf` mount. The image SHALL accept the operator-supplied `RADIOBOX_WAKE_CAPTURE_DEVICE` value verbatim, where the value is one of the PCM alias names enumerated by PortAudio (NOT the raw ALSA `hw:CARD=name,DEV=n` syntax — PortAudio does not parse that form).

#### Scenario: Aliased capture device opens cleanly inside the container

- **WHEN** the wakeword container starts with `RADIOBOX_WAKE_CAPTURE_DEVICE=plug_C50` and `/dev/snd` is mounted with the `audio` GID
- **THEN** PortAudio enumeration inside the container lists a device matching the configured name
- **AND** the openwakeword loop opens the capture stream without raising `ValueError: No input device matching ...`

#### Scenario: ALSA config is present in the built image

- **WHEN** the wakeword container image is built and inspected at runtime
- **THEN** `test -f /etc/asound.conf` inside the container exits 0
- **AND** the file declares at least a `pcm.default` entry that resolves to a `hw:` PCM
- **AND** `arecord -L` inside the container lists at least `default` and a `hw:` entry without referencing host paths

#### Scenario: Capture device override always wins over the baked default

- **WHEN** the operator sets `RADIOBOX_WAKE_CAPTURE_DEVICE` to a value other than `default`
- **THEN** the wakeword service uses the override and does not fall back to the baked default
- **AND** the override is reflected in the service's startup log line for the chosen capture device

