# XVF3800 48 kHz flash — operator runbook

Drives the kitchen XVF3800 from the 16 kHz firmware (today) to the 48 kHz
firmware, then through the `tee-48k` / `direct-48k` A/B. Openspec change:
`xvf3800-48khz-audio-profile`. There is **one** mic, no spare — every step below
is recovery-safe (the Factory DFU partition stays intact; rollback is one
command).

## What's already prepared (done 2026-06-04)
- `dfu-util` installed on the Pi; firmware staged + checksum-verified at
  `/opt/radiobox/xvf-firmware/` (`v2.0.6` restore + `v2.0.9_48k` target).
- The flash tool is staged at `/opt/radiobox/xvf-firmware/xvf_flash.sh`
  (canonical source: `deploy/scripts/xvf_flash.sh`).
- Live baseline: `VERSION 2 0 6 · ua-io16-sqr · serial 114993701261100198`,
  **Factory DFU partition present** (recovery backstop confirmed).
- Profile is `tee-16k` (today's behaviour), deployed + `verify-pi` green.

Run everything as root on the Pi. Define a shortcut first:
```bash
ssh mazhewitt@radiobox-pi
FW=/opt/radiobox/xvf-firmware
sudo $FW/xvf_flash.sh status      # sanity: identity + Factory present + marker
```

> **Audio note:** each flash reboots the device; the kitchen audio drops for a
> few seconds and the USB sound card re-enumerates. Do these when a short
> interruption is fine. The speaker cable stays in the **dongle** until Phase 3.

---

## Phase 0 — prove recovery (first real flash; identity-preserving)
Re-flashes the **same** v2.0.6 firmware to prove the dfu-util flash loop works on
this unit and the chip returns identical. Writes the green marker that unlocks
`flash-48k`.
```bash
sudo $FW/xvf_flash.sh prove-recovery
```
Expect: `recovery backstop OK` → flash → `GREEN: recovery proven`. If it does
**not** end green, STOP — do not flash 48k.

Then redeploy so the running stack rebinds the (unchanged) 16 kHz device cleanly:
```bash
# on the laptop:
make verify-pi      # should stay all-green on tee-16k
```

## Phase 1 — flash the 48 kHz firmware
```bash
sudo $FW/xvf_flash.sh flash-48k
sudo $FW/xvf_flash.sh status      # expect BLD_MSG=ua-io48-sqr, rate path now 48k
```
The gate refuses unless the Phase 0 marker exists and the Factory partition is
still present.

## Phase 2 — deploy tee-48k (dongle still the speaker, full-band AEC ref)
Cable stays in the dongle.
```bash
# on the laptop:
make deploy-pi  EXTRA="-e xvf_audio_profile=tee-48k"   # or set it in host_vars
make verify-pi
```
> Note: set `xvf_audio_profile: "tee-48k"` in
> `deploy/ansible/inventory/host_vars/radiobox-pi.yml` (or pass `-e`). Probe XVF2
> now expects the device at **48000**.

Then re-tune + test the AEC for the new full-band reference:
```bash
sudo /path/to/xvf_aec_calibrate.sh   # re-measure the ~70 ms AEC-ref delay
# run the bleed/double-talk check (preroll-radio-bleed-needs-aec)
```

## Phase 3 — A/B against direct-48k (CABLE MOVES HERE)
Only now: **deploy direct-48k first, then move the speaker cable from the dongle
into the ReSpeaker 3.5 mm jack.**
```bash
# on the laptop:
make deploy-pi  EXTRA="-e xvf_audio_profile=direct-48k"   # tee daemon off, plug_XVF3800
# >>> now unplug the speaker cable from the dongle and into the ReSpeaker jack <<<
make verify-pi   # Probe XVF1: tee absent, no dongle reference; XVF2: 48000
```
Re-run the same bleed/double-talk test and compare against tee-48k. Record the
winner; that decision is the change's final follow-up.

---

## Rollback (any time)
Back to today's 16 kHz + dongle:
```bash
# if the cable was moved, put it back in the dongle first
sudo $FW/xvf_flash.sh rollback-16k
# on the laptop:
make deploy-pi  EXTRA="-e xvf_audio_profile=tee-16k"
make verify-pi
```
Between the two 48 kHz profiles (`tee-48k` ↔ `direct-48k`) rollback is
config-only — no reflash, just redeploy with the other profile.

## If a flash goes bad (device won't enumerate as a sound card)
The Factory partition still answers DFU. Re-flash v2.0.6:
```bash
sudo dfu-util -l                                    # should still list the device
sudo dfu-util -R -e -a 1 -D $FW/respeaker_xvf3800_usb_dfu_firmware_v2.0.6.bin
```
Only if `dfu-util -l` shows **nothing** is it a true brick — then power off, hold
the mute button, power on (Safe-Mode DFU), and re-flash. (Not expected; the
Factory partition is the normal backstop.)
