## Context

The Pi satellite plays audio through a `radiobox-audio-tee` daemon (`crates/radiobox-audio-tee`) that fans a single `plug_tee` sink out to two USB devices: the Apple USB-C dongle (48 kHz, the actual speaker) and the ReSpeaker XVF3800 (`hw:CARD=Array`, 16 kHz, AEC reference only). This two-device split exists *solely* because the shipped XVF3800 firmware (`ua-io16-sqr`, v2.0.6) caps USB audio at 16 kHz, so a separate dongle was needed for full-rate playback. The cost: two independent clock domains stitched in software, a six-knob drift-correction controller, and an AEC reference band-limited to 8 kHz (poor echo cancellation of high-frequency music content).

Seeed has now published `respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin` (`ua-io48-sqr`), a USB-mode 48 kHz stereo build with AEC intact and ReSpeaker board features retained. This collapses the original `.scratch/xvf3800-48khz-audio-fidelity/` plan to a DFU flash plus host-config flip.

**Hard constraint:** there is exactly one XVF3800 — the production kitchen unit. No spare to de-risk on. Any flash must be reversible, and brick-recovery must be proven before the first irreversible step.

Affected surfaces: `deploy/ansible/inventory/host_vars/radiobox-pi.yml`, `satellite/etc/asound.conf`, `deploy/ansible/roles/quadlet_install/` (the `radiobox-audio-tee.container.j2` unit + role gating), `deploy/ansible/roles/xvf3800_init/` (AEC tuning), `deploy/scripts/` (new flash tool, alongside `xvf_aec_calibrate.sh` / `xvf_aec_measure.sh`), and `crates/radiobox-audio-tee` (XVF worker gains a 48k pass-through mode).

## Goals / Non-Goals

**Goals:**
- A single `xvf_audio_profile` host_var that switches the satellite between three topologies (`tee-16k` / `tee-48k` / `direct-48k`) by driving every dependent var in lockstep.
- Default `tee-16k` is byte-for-byte today's behaviour — the change is a no-op until explicitly flipped.
- `tee-48k` ↔ `direct-48k` switch with host_vars + `make deploy-pi` only, on one flashed firmware, no reflash.
- A flash script that cannot flash the 48k bin unless Safe-Mode DFU recovery has been proven on the unit first.
- The `radiobox-audio-tee` crate/daemon retained and functional for `tee-16k` and `tee-48k`.

**Non-Goals:**
- Choosing the operational winner between `tee-48k` and `direct-48k` (separate A/B listening task).
- Deleting the audio-tee daemon or the dongle wiring (only deprecated later, if `direct-48k` wins).
- Any wake-word model change — OpenWakeWord keeps receiving 16 kHz via the ALSA plug downsample in every profile.
- i2s-mode firmware, 6-channel firmware, or self-built firmware (all tombstoned in the scratch note).

## Decisions

### D1: One `xvf_audio_profile` enum var, not a scatter of booleans
A single string `xvf_audio_profile: tee-16k | tee-48k | direct-48k` is the source of truth; all dependent vars are derived from it via Ansible (a `vars`/`when` mapping or a per-profile vars file). 
- **Why:** the failure mode this change exists to prevent is flipping firmware without flipping host config in lockstep (→ silence or a dead wake loop). A single enum makes an inconsistent state unrepresentable. 
- **Alternative rejected:** leaving the existing individual vars (`audio_tee_enabled`, the `*_device` set, dmix rate) as the interface — too easy to set a contradictory combination by hand.

### D2: Profile drives the device matrix; `wake_capture_device` is invariant
The profile sets `audio_tee_enabled`, the playback `*_device` vars (`wake_ack_device`, `piper_output_device`, `wake_chime_device`, `resolver_playback_device`, `librespot_alsa_device`), `resolver_alsa_device`, the `asound.conf` XVF dmix slave rate, and the tee XVF-branch mode. `wake_capture_device` stays `plug_XVF3800` in all three.
- **Why:** capture is always the XVF mics regardless of playback topology; pinning it removes a needless axis of variation.

| var | `tee-16k` | `tee-48k` | `direct-48k` |
|---|---|---|---|
| firmware | ua-io16 | ua-io48 | ua-io48 |
| `audio_tee_enabled` | true | true | false |
| playback `*_device` | `plug_tee` | `plug_tee` | `plug_XVF3800` |
| `resolver_alsa_device` | `hw:CARD=Dongle` | `hw:CARD=Dongle` | `plug_XVF3800` |
| `wake_capture_device` | `plug_XVF3800` | `plug_XVF3800` | `plug_XVF3800` |
| asound XVF dmix `rate` | 16000 | 48000 | 48000 |
| tee XVF branch | 48k→16k resample | 48k pass-through | n/a (daemon off) |
| AEC ref delay | ~70 ms | ~70 ms (re-cal) | n/a (internal) |

### D3: Recovery-readiness is a hard gate inside the flash script, not a runbook step
A new `deploy/scripts/xvf_flash.sh` performs: (1) read + archive current `VERSION`/`BLD_MSG`/`SERIAL` to a timestamped file (the known-good restore point); (2) `prove-recovery`: verify the **Factory DFU partition is present**, verify the staged v2.0.6 restore bin's sha256, then round-trip re-flash v2.0.6 and confirm the device returns to its archived identity — and record a green marker keyed to the unit serial; (3) only then permit flashing the 48k bin (which re-checks the Factory partition + the 48k bin's sha256). Refuses step 3 if the marker is absent/stale.
- **Why:** with no spare, "verify recovery first" must be enforced by the tool, not trusted to discipline.
- **CORRECTION (verified on the unit 2026-06-04):** the original "mute-held-at-boot Safe-Mode DFU" model was wrong for the normal upgrade. The XVF3800 exposes a USB Run-Time DFU interface with **two partitions** (`dfu-util -l`): alt 1 "reSpeaker DFU **Upgrade**" and alt 0 "reSpeaker DFU **Factory**". The flash writes only alt 1 (`sudo dfu-util -R -e -a 1 -D <bin>`); the Factory image (alt 0) is never touched and keeps DFU reachable even after a bad Upgrade flash — so recovery is just re-running dfu-util with v2.0.6, and the gate's real backstop check is "Factory partition present". The flash is therefore SSH-runnable; no human button-press for a normal upgrade. The mute-held-at-boot Safe-Mode DFU remains only the deeper manual fallback for a true non-enumerating brick (e.g. a bad `save_configuration`, repo issue #8).
- **Alternative rejected:** buy a spare to bench-test — viable but adds cost + delay; the Factory-partition backstop + script-gate gives the same safety on the single unit.

### D4: 16k restore bin is a tracked artifact, not "download it later"
The exact `ua-io16-sqr` bin matching the currently-deployed firmware is captured/committed (or its provenance pinned) as the restore target before any 48k flash, so rollback never depends on locating the right historical bin under pressure.
- **Why:** rollback-to-`tee-16k` is the escape hatch for the whole change; it must be a known, on-hand file.

### D5: XVF worker gains a pass-through mode, reusing the existing fan-out
For `tee-48k`, the daemon's XVF worker skips the 48k→16k rubato resample and writes native 48k dual-mono; the dongle worker and the reader/downmix are unchanged. Selected by an env var rendered from the profile (consistent with the existing `RADIOBOX_AUDIO_TEE_*` env surface).
- **Why:** smallest delta — the audible dongle path is untouched, so `tee-48k` is the low-risk AEC upgrade. The ~70 ms AEC-ref delay still applies (dongle is still the acoustic path) but is re-calibrated since the reference branch no longer resamples.
- **Alternative rejected:** a separate daemon binary per profile — needless duplication.

### D6: Daemon stays in tree; `direct-48k` gates it off via the existing `audio_tee_enabled`
`direct-48k` sets `audio_tee_enabled: false`, so the Quadlet unit isn't installed/started and playback routes straight to `plug_XVF3800` → onboard DAC. The crate and unit template remain.
- **Why:** `tee-16k`/`tee-48k` still need the daemon; deletion is premature until the A/B picks `direct-48k`. Keeping it also means rollback is config-only.

## Risks / Trade-offs

- **Native AEC on the real `ua-io48` build is unproven on this board** → `direct-48k` is shipped as a *selectable* profile, not the default; the bleed/double-talk test (`preroll-radio-bleed-needs-aec`) is run per profile before any default change.
- **Onboard TLV320AIC3104 DAC quality (direct-48k) vs the Apple dongle** → **measured by ear 2026-06-04: the onboard DAC is "a bit flatter than the Apple dongle, but good enough."** A small playback-fidelity cost, far outweighed by the double-talk AEC gain (5/5 vs 2/5; ~25 dB more cancellation). Accepted; `direct-48k` adopted.
- **`AEC_FAR_EXTGAIN` auto-tracks host volume in UA mode (User Guide §4.2.6)** → interacts with the `project_dongle_volume_and_aec_gain` finding; AEC re-tune (`xvf3800_init`) is part of bring-up per 48k profile, not assumed unchanged.
- **`save_configuration 1` can wedge the chip into Safe-Mode-only recovery (repo issue #8)** → recovery is proven *before* any config write; the same proven path un-wedges a bricked config.
- **Inconsistent manual var combination** → mitigated by D1 (single enum is the only intended interface; the individual vars are derived, not hand-set).
- **Firmware/host-config skew** (48k firmware flashed but profile left at `tee-16k`, or vice-versa) → `make verify-pi` + an `arecord --dump-hw-params` rate assertion per profile surface the mismatch; the flash script records the flashed build so deploy can warn on skew.

## Migration Plan

1. **Phase 0 (prove the net):** archive known-good config; pin the 16k restore bin; run `xvf_flash.sh` Safe-Mode round-trip on the current 16k firmware → green marker. **Gate:** not green ⇒ stop, do not flash 48k.
2. **Phase 1 (flash once):** `xvf_flash.sh` flashes `v2.0.9_48k`.
3. **Phase 2 (A/B, no reflash):** `xvf_audio_profile=tee-48k` → `make deploy-pi` → re-cal AEC delay → verify + bleed test. Then `xvf_audio_profile=direct-48k` → `make deploy-pi` → verify + bleed test. Compare.
4. **Rollback (any time):** `xvf_audio_profile=tee-16k` → re-flash 16k restore bin → `make deploy-pi`. Config-only between the two 48k profiles; one DFU to leave 48k entirely.

## Open Questions

- ~~Does the audible clock-drift glitch bother us enough to take on `direct-48k`'s DAC/volume/AEC risk~~ **RESOLVED 2026-06-04 — `direct-48k` wins the A/B decisively.** Double-talk over radio: direct-48k 5/5 wake detections vs tee-48k 2/5; AEC residual during music −30 to −43 dB (direct) vs −12 to −18 dB (tee), at a *louder* radio volume. The chip's internal, perfectly-aligned reference (single clock domain, full-band) cancels music ~25 dB better than the daemon-fed external reference, so voice clears threshold reliably. Onboard DAC quality was fine by ear; volume via the `PCM` mixer control on `hw:CARD=Array`. Follow-up: the audio-tee daemon + dongle can now be deprecated (left in tree for rollback safety until that's done as separate work).
- ~~Exact provenance/version of the "current matching 16k restore bin"~~ **RESOLVED 2026-06-04:** the live chip is v2.0.6 (`BLD_REPO_HASH 4711e91…`), and the vendor repo's `respeaker_xvf3800_usb_dfu_firmware_v2.0.6.bin` is an exact-match restore bin (so the recovery round-trip is identity-preserving). Both it and `..._v2.0.9_48k.bin` are staged at `/opt/radiobox/xvf-firmware/` on the Pi with sha256 pinned in `xvf_flash.sh`. Unit serial `114993701261100198`; Factory DFU partition confirmed present.
- Whether the AEC ref-delay re-calibration for `tee-48k` lands close enough to today's ~70 ms to reuse, or needs a fresh `xvf_aec_calibrate.sh` sweep.
