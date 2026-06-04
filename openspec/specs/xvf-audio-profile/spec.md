# xvf-audio-profile Specification

## Purpose
TBD - created by archiving change xvf3800-48khz-audio-profile. Update Purpose after archive.
## Requirements
### Requirement: Single profile var selects the satellite audio topology

The Pi satellite deployment SHALL expose a single host variable `xvf_audio_profile` with exactly three permitted values — `tee-16k`, `tee-48k`, `direct-48k` — that is the sole intended interface for selecting the XVF3800 playback/AEC topology. The deployment SHALL derive all dependent configuration (the `audio_tee_enabled` flag, the playback `*_device` variables, `resolver_alsa_device`, and the `asound.conf` XVF dmix slave rate) from this profile in lockstep, such that an internally inconsistent combination cannot be produced by selecting a profile. `wake_capture_device` SHALL remain `plug_XVF3800` for all three profiles. The deployment SHALL fail with a clear error if `xvf_audio_profile` is set to any value outside the three permitted ones.

#### Scenario: Each profile renders a consistent device matrix

- **WHEN** `make deploy-pi` runs with `xvf_audio_profile=tee-48k`
- **THEN** `audio_tee_enabled` resolves to `true`, the playback `*_device` vars resolve to `plug_tee`, `resolver_alsa_device` resolves to `hw:CARD=Dongle`, and the rendered `asound.conf` XVF dmix slave rate is `48000`
- **AND** `wake_capture_device` resolves to `plug_XVF3800`

#### Scenario: direct-48k disables the tee and routes to the onboard DAC

- **WHEN** `make deploy-pi` runs with `xvf_audio_profile=direct-48k`
- **THEN** `audio_tee_enabled` resolves to `false` and the `radiobox-audio-tee` Quadlet unit is not installed/started
- **AND** every playback `*_device` var resolves to `plug_XVF3800` (the chip's onboard DAC path), and no playback var references `hw:CARD=Dongle`

#### Scenario: Unknown profile value fails the deploy

- **WHEN** `make deploy-pi` runs with `xvf_audio_profile=foo`
- **THEN** the deploy exits non-zero with an error naming `xvf_audio_profile` and listing the three permitted values
- **AND** no partial reconfiguration is applied to the Pi

### Requirement: Default profile reproduces today's behaviour exactly

The default value of `xvf_audio_profile` SHALL be `tee-16k`, which SHALL reproduce the satellite's behaviour prior to this change byte-for-byte: 16 kHz XVF firmware, `radiobox-audio-tee` daemon active, the Apple USB-C dongle as the 48 kHz audible output, and the XVF3800 receiving a 48 kHz→16 kHz downsampled AEC reference. A deployment that does not set `xvf_audio_profile` SHALL behave identically to a deployment from before this change, requiring no firmware flash and no hardware change.

#### Scenario: Unset profile is a no-op against the prior baseline

- **WHEN** `make deploy-pi` runs on a Pi still on `ua-io16-sqr` firmware with `xvf_audio_profile` unset
- **THEN** the resolved device matrix equals the pre-change configuration (tee daemon on, playback via `plug_tee`, `resolver_alsa_device=hw:CARD=Dongle`, XVF dmix slave rate 16000)
- **AND** `make verify-pi` reports green

### Requirement: The two 48 kHz profiles switch without re-flashing firmware

Once the XVF3800 has been flashed to the 48 kHz (`ua-io48-sqr`) firmware, switching between `tee-48k` and `direct-48k` SHALL require only changing `xvf_audio_profile` and running `make deploy-pi` — no DFU re-flash. Only returning to `tee-16k` SHALL require flashing the 16 kHz restore firmware back. The deployment of `tee-48k` and `direct-48k` SHALL both assume the 48 kHz firmware is present and SHALL surface a clear mismatch error (rather than silently misbehaving) when the connected firmware rate does not match the selected profile.

#### Scenario: tee-48k ↔ direct-48k is config-only on flashed firmware

- **WHEN** the XVF3800 is on `ua-io48-sqr` firmware and the operator changes `xvf_audio_profile` from `tee-48k` to `direct-48k` and runs `make deploy-pi`
- **THEN** the switch completes without any DFU flash step
- **AND** `arecord --dump-hw-params hw:CARD=Array,DEV=0` reports a 48000 rate in both profiles

#### Scenario: Profile/firmware rate mismatch is surfaced

- **WHEN** `xvf_audio_profile=direct-48k` is deployed but the connected XVF3800 still reports a 16 kHz native rate (`arecord --dump-hw-params` shows 16000)
- **THEN** `make verify-pi` exits non-zero with an error identifying the firmware-rate / profile mismatch
- **AND** the operator is directed to either flash the 48 kHz firmware or select `tee-16k`

### Requirement: Recovery-readiness is proven before the first 48 kHz flash

The deployment SHALL provide a flash procedure (script) that refuses to write the 48 kHz firmware unless recovery-readiness has first been proven on the connected unit. The XVF3800 exposes a USB Run-Time DFU interface with two partitions (`dfu-util -l`): alt 1 "reSpeaker DFU Upgrade" and alt 0 "reSpeaker DFU Factory"; the flash writes only the Upgrade partition (`dfu-util -R -e -a 1 -D <bin>`), so the untouched Factory partition is the recovery backstop that keeps DFU reachable after a bad Upgrade flash. Proving recovery SHALL consist of: archiving the current device identity (`VERSION`, `BLD_MSG`, `SERIAL`) to a timestamped restore record; verifying the Factory partition is present; verifying the staged matching restore bin (v2.0.6) against its known-good sha256; then round-trip re-flashing that restore bin and confirming the device returns to its archived identity. The script SHALL record a green recovery marker tied to the connected unit (by serial), and SHALL refuse the 48 kHz flash if that marker is absent, if the Factory partition is not present, or if the staged 48 kHz bin fails its sha256 check. A non-enumerating brick (e.g. a bad `save_configuration`, Seeed repo issue #8) is the documented case for the deeper manual mute-held-at-boot Safe-Mode DFU fallback.

#### Scenario: 48k flash blocked until recovery proven

- **WHEN** the operator invokes the flash script to write the 48 kHz firmware with no prior recovery marker for the connected unit
- **THEN** the script exits non-zero without writing the 48 kHz firmware
- **AND** it instructs the operator to run `prove-recovery` first

#### Scenario: Recovery proof records a green marker

- **WHEN** the operator runs `prove-recovery`, the Factory partition is present, the restore bin's sha256 matches, and the round-trip re-flash returns the device to its archived `VERSION`/`BLD_MSG`/`SERIAL`
- **THEN** the script records a green recovery marker referencing the connected unit serial and the archived identity
- **AND** a subsequent 48 kHz flash invocation against the same unit is permitted to proceed

#### Scenario: Missing Factory partition blocks the proof

- **WHEN** `prove-recovery` runs but the Factory DFU partition (alt 0) is not visible via `dfu-util -l`
- **THEN** the script exits non-zero without writing any firmware and records no green marker
- **AND** it warns that the recovery backstop is missing

### Requirement: 16 kHz restore firmware is retained as the rollback target

The exact `ua-io16-sqr` firmware image matching the currently-deployed build SHALL be retained as an on-hand, version-pinned artifact before any 48 kHz flash, so that rollback to `tee-16k` never depends on locating a historical firmware under pressure. The restore record produced during recovery (the archived `VERSION`/`BLD_MSG`/config) SHALL identify which restore image is the correct match for the unit.

#### Scenario: Rollback restores the single-path 16 kHz stack

- **WHEN** the operator selects `xvf_audio_profile=tee-16k`, flashes the retained 16 kHz restore image, and runs `make deploy-pi`
- **THEN** the unit returns to the pre-change `ua-io16-sqr` behaviour with the tee daemon and dongle audible path
- **AND** `make verify-pi` reports green for the `tee-16k` profile

