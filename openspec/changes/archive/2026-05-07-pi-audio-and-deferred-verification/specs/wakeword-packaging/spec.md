## ADDED Requirements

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
