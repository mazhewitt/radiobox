## ADDED Requirements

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
