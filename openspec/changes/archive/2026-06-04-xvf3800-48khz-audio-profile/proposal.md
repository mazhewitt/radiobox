## Why

Seeed has published `respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin` (`ua-io48-sqr`, USB-mode, 48 kHz stereo, AEC fully functional, retaining LED ring / mute button / onboard DAC), unblocking the long-shelved 48 kHz work tracked in `.scratch/xvf3800-48khz-audio-fidelity/`. This lets us feed the chip's AEC a **full-band (48 kHz / 24 kHz-bandwidth) reference** instead of today's 8 kHz-limited downsampled reference — directly improving echo cancellation while music plays — and optionally retire the Apple-dongle + audio-tee clock-bridging entirely. The constraint that shapes this change: there is exactly **one** XVF3800 (the production kitchen Pi), so the migration must be fully reversible and brick-safe.

This is a Phase 3 (on-VM/on-Pi container deployment) change scoped to the Pi satellite deployment target. No content tiers are involved.

## What Changes

- Add a single host_var **`xvf_audio_profile`** with three values that select the satellite's playback/AEC topology:
  - **`tee-16k`** (default — exactly today's behaviour): 16 kHz firmware, `radiobox-audio-tee` daemon on, Apple dongle is the 48 kHz speaker, XVF gets a 48k→16k **downsampled** AEC reference.
  - **`tee-48k`**: 48 kHz firmware, dongle still the speaker (audible path unchanged), tee XVF branch passes **native 48 kHz** as the AEC reference (no downsample) for full-band echo cancellation during music.
  - **`direct-48k`**: 48 kHz firmware, XVF onboard DAC plays 48 kHz to the A10, **no dongle**, audio-tee daemon **off**, internal AEC reference, single clock domain (eliminates clock-drift glitches).
- The profile drives, in lockstep: the playback `*_device` host_vars, `resolver_alsa_device`, `audio_tee_enabled`, the `asound.conf` XVF dmix slave rate (16000 vs 48000), and the tee XVF-branch resample/AEC-delay behaviour. `wake_capture_device` stays `plug_XVF3800` in all profiles.
- Add a **safe-flash script** that DFU-flashes the XVF3800 and **refuses to flash the 48k bin unless Safe-Mode DFU recovery has been proven first** — i.e. a round-trip re-flash of the current matching 16 kHz restore bin (mute-held-at-boot recovery) has been logged green. This also de-risks the `save_configuration 1` brick path (Seeed repo issue #8).
- Default is a **no-op**: until `xvf_audio_profile` is explicitly flipped and the firmware flashed, the Pi behaves exactly as today.
- `tee-48k` and `direct-48k` run on the **same** flashed 48k firmware — switching between them is host_vars + `make deploy-pi` only, **no reflash**. Only rollback to `tee-16k` requires a DFU back to the 16 kHz bin.
- The `radiobox-audio-tee` daemon and crate **stay in the tree** (not deleted) — `tee-16k` and `tee-48k` depend on it; it is deprecated only if `direct-48k` is later chosen as the permanent winner.

Out of scope: picking the operational winner between `tee-48k` and `direct-48k`. This change delivers the switching mechanism and safe flash tooling; the A/B listen + AEC comparison that selects the default is a follow-up operational task, not part of this change's acceptance.

## Capabilities

### New Capabilities
- `xvf-audio-profile`: Profile-driven selection of the satellite's XVF3800 playback/AEC topology (`tee-16k` / `tee-48k` / `direct-48k`), including the 48 kHz firmware support and the Safe-Mode-gated flash procedure that keeps the single production mic recoverable.

### Modified Capabilities
- `audio-tee`: The XVF reference branch rate becomes profile-dependent (16 kHz downsample for `tee-16k`, native 48 kHz pass-through for `tee-48k`), and the daemon's presence in the playback path becomes profile-gated (absent in `direct-48k`, where playback goes directly to the XVF onboard DAC). Today's spec hardcodes a 16 kHz XVF branch and an always-present daemon.

## Impact

- **Config**: `deploy/ansible/inventory/host_vars/radiobox-pi.yml` (new `xvf_audio_profile` + profile-conditional device vars), `satellite/etc/asound.conf` (profile-conditional XVF dmix slave rate + direct vs tee routing).
- **Deployment**: `deploy/ansible/roles/quadlet_install/templates/radiobox-audio-tee.container.j2` and the role logic (gate the unit on `audio_tee_enabled`, already partly present); `xvf3800_init` role (AEC re-tune knobs may shift per profile).
- **Tooling**: new safe-flash script under `deploy/scripts/` (DFU + Safe-Mode-recovery gate), alongside the existing `xvf_aec_calibrate.sh` / `xvf_aec_measure.sh`.
- **Daemon**: `crates/radiobox-audio-tee` XVF worker gains a native-48k pass-through mode (no resample) for `tee-48k`; retained for `tee-16k`.
- **Hardware (manual, operator step)**: one-time DFU flash of the kitchen XVF3800 to `v2.0.9_48k`, gated on proven Safe-Mode recovery. Single unit, no spare.
- **Verification**: `make verify-pi` green; `arecord --dump-hw-params` shows the expected rate per profile; arm's-length wake-word confidence re-baselined per profile; bleed/double-talk (`preroll-radio-bleed-needs-aec`) re-run per profile.
