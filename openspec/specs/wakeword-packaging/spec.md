# wakeword-packaging Specification

## Purpose
Defines the packaging requirements for the wakeword container image, including the earcon audio asset.
## Requirements
### Requirement: Satellite container image includes earcon audio asset

The wakeword container image SHALL include a short earcon WAV file (`boop.wav`) bundled at the runtime path `/opt/radiobox/canned/boop.wav`, registered as the `boop` cue in the canned manifest's `[cues]` section. The earcon SHALL be a short (~250 ms) mono 16 kHz 16-bit PCM WAV suitable for playback via `sounddevice`. The asset SHALL be available at runtime without any network fetch. The canned cue directory SHALL be exposed in the satellite `canned` module as a `CANNED_DIR` constant so tests can reference it.

#### Scenario: No earcon plays on wake detection

- **WHEN** the wakeword service detects a wake word above threshold (in `alsa` mode)
- **AND** the `/listening/start` POST resolves (acknowledged, `paused:false`, timed out or errored)
- **THEN** the service opens the VAD-endpointed capture immediately, without playing any audio cue in between
- **AND** the only boop the satellite plays is the late-boop cue (`/opt/radiobox/canned/boop.wav`, resolved from the canned manifest `[cues]` section), played after a first-window no-speech bail as defined in the `wake-word-loop` capability

#### Scenario: Earcon asset is present in the built container image at the runtime path

- **WHEN** the wakeword container image is built and inspected at runtime
- **THEN** running `test -f /opt/radiobox/canned/boop.wav` inside the container exits 0
- **AND** `boop` is registered under the `[cues]` section of `/opt/radiobox/canned/manifest.toml`
- **AND** the file is a valid mono 16-bit PCM WAV under 32 KiB
- **AND** no runtime network request is needed to access it

#### Scenario: Canned cue directory constant is importable for tests

- **WHEN** a test imports the satellite `canned` module
- **THEN** a `CANNED_DIR` constant is exposed
- **AND** it defaults to `/opt/radiobox/canned` (the production runtime path) and is overridable via `RADIOBOX_CANNED_DIR`
- **AND** tests can point the manifest loaders at a fixture canned directory (e.g. the repository's `sounds/canned/`) so the boop cue resolves without the production image

### Requirement: Wakeword container image ships ALSA configuration sufficient to open USB capture devices

The wakeword container image SHALL ship a default `/etc/asound.conf` defining named PCM aliases (e.g. `hw_XVF3800`, `plug_XVF3800`, `kitchen_capture`) such that PortAudio inside the container enumerates the USB capture device by alias name without requiring a host-side `/etc/asound.conf` mount. The image SHALL accept the operator-supplied `RADIOBOX_WAKE_CAPTURE_DEVICE` value verbatim, where the value is one of the PCM alias names enumerated by PortAudio (NOT the raw ALSA `hw:CARD=name,DEV=n` syntax — PortAudio does not parse that form).

#### Scenario: Aliased capture device opens cleanly inside the container

- **WHEN** the wakeword container starts with `RADIOBOX_WAKE_CAPTURE_DEVICE` set to a PCM alias shipped in the image's `/etc/asound.conf` (`kitchen_capture` when PipeWire owns the card, or `plug_XVF3800` on the legacy ALSA rollback path) and `/dev/snd` is mounted with the `audio` GID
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

