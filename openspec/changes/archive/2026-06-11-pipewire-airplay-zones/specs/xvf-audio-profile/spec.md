## REMOVED Requirements

The three-value `xvf_audio_profile` topology matrix is decommissioned. With the full PipeWire migration (see capability `speaker-zones`), the satellite runs a single fixed topology — PipeWire owning the XVF3800 DAC on the 48 kHz firmware — so there is no profile to select, no `audio_tee_enabled` to derive, and no tee/dongle device matrix. The XVF DFU **recovery-readiness** requirement is intentionally retained (it guards firmware flashing, which is orthogonal to audio routing) and is therefore not part of this delta.

### Requirement: Single profile var selects the satellite audio topology

**Reason:** There is one fixed PipeWire topology; the `xvf_audio_profile` var and its derived `audio_tee_enabled`/`*_device`/dmix-rate matrix no longer exist.
**Migration:** Remove `xvf_audio_profile` and its derivations from inventory; audio routing is configured in PipeWire/WirePlumber, not via this var.

### Requirement: Default profile reproduces today's behaviour exactly

**Reason:** The `tee-16k` default (audio-tee daemon + dongle + 16 kHz downsampled AEC reference) is removed; the satellite runs the single PipeWire topology on 48 kHz firmware.
**Migration:** None — the legacy `tee-16k` baseline is retired pre-production; rollback is git-revert + redeploy.

### Requirement: The two 48 kHz profiles switch without re-flashing firmware

**Reason:** With a single topology there are no `tee-48k`/`direct-48k` profiles to switch between.
**Migration:** None — the XVF stays on 48 kHz firmware; routing changes (if ever) are PipeWire config.

### Requirement: 16 kHz restore firmware is retained as the rollback target

**Reason:** Rolling back to the `tee-16k` profile is no longer a supported path (the tee is decommissioned), so the 16 kHz firmware is not a routing-rollback target.
**Migration:** The XVF stays on 48 kHz firmware. (Physically retaining a 16 kHz image as a generic firmware artifact is fine, but it is no longer a Radiobox audio-topology rollback target; the DFU recovery-readiness requirement remains in force for any firmware flash.)
