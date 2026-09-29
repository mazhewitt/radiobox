## MODIFIED Requirements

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
