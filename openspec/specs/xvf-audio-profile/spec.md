# xvf-audio-profile Specification

## Purpose

The `xvf_audio_profile` topology matrix (`tee-16k`, `tee-48k`, `direct-48k`) and its derived configuration vars are decommissioned by the `pipewire-airplay-zones` change. The satellite now runs a single fixed PipeWire topology on 48 kHz firmware. The XVF DFU **recovery-readiness** requirement is retained here as it guards firmware flashing, which is orthogonal to audio routing.

## Requirements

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


