# XVF3800 PCM playback level resets to UAC default on USB enumeration

Status: resolved (2026-07-12) — retried-apply fix implemented in `deploy/ansible/roles/xvf3800_init/` (oneshot `radiobox-xvf3800-pcm-restore.service` fired by `86-radiobox-xvf3800-replug.rules`, baseline threaded from `xvf3800_init_pcm_baseline`, now a proper role default = 30; kitchen host_var = 42) + `verify.sh` Probe XVF3. Deployed and PHYSICALLY VALIDATED on the kitchen Pi 2026-07-12: a real unplug/replug left numids 5/6 at 42,42/42. The FIRST physical replug caught a second writer the synthetic probe couldn't: the pipewire container entrypoint set `amixer sset PCM 100%` (= 60) on every engine start — including the restart the replug-recovery oneshot fires — clobbering the baseline right after restore. Fixed by deriving `pipewire_xvf_pcm_level` (70%) from `xvf3800_init_pcm_baseline` in radiobox-pi host_vars; Probe XVF3 now asserts writer consistency. Design decision: the oneshot restores the BASELINE, not a user-set volume (§D9 unified knob) — the resolver keeps no volume state, so re-applying "current user volume" would need resolver-side persistence; deferred as out of scope. ARCHIVED 2026-08-02; its FOLLOW-UP was hoisted to `.scratch/volume-set-perceptual-feel/02-spl-recalibration-after-pcm-baseline.md` so archiving would not bury it. FOLLOW-UP: 42 steps = −18 dB and is audibly quieter than the 0 dB the entrypoint bug had been unintentionally pinning — the §D9 SPL recalibration (A10 analog dial vs a higher baseline) is now actually pending in practice.
Reported: 2026-05-31
Reporter: mazda

## UPDATE 2026-06-06 — hardware testing disproved the simple fix

The proposed udev rule below (and even the stock `90-alsa-restore.rules`) does
**not** work. Tested end-to-end on the kitchen Pi:

- A udev `add` rule keyed on `2886:001a` with `ENV{DEVTYPE}=="usb_device"` and a
  `sleep 1` was installed and confirmed (via `udevadm test`) to **match** the
  device add event and collect the RUN. But after a real replug, numid 5 was
  still **37** (numid 6 = 60).
- Root cause: `90-alsa-restore.rules` runs `alsactl restore` on the `controlC*`
  sound add (after our usb_device add) and restores `/var/lib/alsa/asound.state`
  — but even after `alsactl store` persisted 60, a real replug still left numid 5
  at 37. The XVF3800 firmware re-asserts its UAC default (numid 5 → ~37; numid 6
  unaffected → 60, hence the L/R asymmetry) at the **tail end** of enumeration,
  *after* every synchronous restorer (our rule AND alsa-restore) has run.
- Proven facts: `alsactl restore Array` and a manual `amixer cset numid=5 60`
  both stick when the device is settled; a settled value is stable for ≥8 s with
  no spontaneous reset. So the value is only clobbered *during* enumeration.

### Robust fix (for the next agent)

Fire a **delayed, decoupled, retried** apply from the udev add — e.g.
`RUN+="/usr/bin/systemd-run --no-block /bin/sh -c 'for i in 1 2 3 4 5; do sleep 2; /usr/bin/amixer -c Array cset numid=5 <baseline>; /usr/bin/amixer -c Array cset numid=6 <baseline>; done'"`.
This runs off the udev worker (no blocking) and keeps re-applying for ~10 s, so
the last write lands *after* the firmware's 37-reset, where it then sticks.
Thread `<baseline>` from `xvf3800_init_pcm_baseline` (role default should be added
to `defaults/main.yml`; kitchen Pi host_var = 100 → amixer clamps to 60). Confirm
with a real replug + `amixer -c Array cget numid=5/6` → both 60. Fixes 1 & 3 of
the original bundle shipped; this was split back out because it is a materially
larger change than the one-liner specified.

---

## Problem

The XVF3800's `Playback Volume` control (`amixer -c Array cset numid=5/6`)
is volatile. It resets to the USB-Audio-Class default (~37 on numid=5 of
the 0–60 range, with numid=6 sometimes staying at 60 → **L/R imbalance of
~23 dB**) on:

- Every USB re-enumeration (chip REBOOT, physical replug)
- Some container restarts that re-open the device
- Pi reboots

The role re-applies the baseline value (`numid=5/6 → 60`) on every
`make update-pi`, but anything that re-enumerates the device between
deploys silently drops the level until the next role run.

## Why this matters

The XVF USB-IN channel feeds the chip's AEC reference signal. An L/R
imbalance on the reference means the AEC builds an inaccurate echo model
on one side. Symptoms range from subtle (slightly degraded cancellation
depth) to obvious (left speaker channel audibly quieter if the speaker
is ever driven from XVF analog out instead of the dongle).

This bit us during the [wakeword-high-volume-aec](../wakeword-high-volume-aec/)
investigation: a chip REBOOT mid-session dropped numid=5 to 37 unnoticed
and confused subsequent measurements until we caught it via `amixer cget`.

## What we know

- Range: 0–60 integer (60 = 0 dB = "100%" in amixer percent)
- UAC enumeration default observed: 37 on numid=5, sometimes 40, with
  numid=6 occasionally retaining the previous setting (asymmetric)
- The role already has this TODO documented in
  [deploy/ansible/roles/xvf3800_init/README.md](../../deploy/ansible/roles/xvf3800_init/README.md)
  "Hot-plug persistence of the PCM playback volume" section
- A udev rule keyed off the XVF3800's VID:PID (`2886:001a`) running
  `amixer -c Array cset numid=5/6 60` on every `add` event would handle this

## Proposed fix

Add `deploy/ansible/roles/xvf3800_init/files/99-xvf3800-pcm-max.rules`:

```
ACTION=="add", SUBSYSTEM=="usb", ATTR{idVendor}=="2886", ATTR{idProduct}=="001a", \
  RUN+="/bin/sh -c 'sleep 1 && amixer -c Array cset numid=5 60 && amixer -c Array cset numid=6 60'"
```

And install via the role with a `notify: udevadm control --reload` handler.
The `sleep 1` lets ALSA finish enumerating the card under its `Array` name
before amixer fires.

Open questions:

- Does the rule need to fire on `bind` events too (driver re-bind without
  re-plug)?
- Should `xvf3800_init_pcm_baseline` (currently 100 via host_var, clamped
  to 60) thread through the rule, or hardcode 60?

## Why I'm flagging this now

The wakeword-high-volume-aec investigation (resolved 2026-05-31 via
`PP_ECHOONOFF=0`) didn't need this fix to land the win. But the imbalance
recurs every time the chip re-enumerates, which makes future debugging
harder: every "chip seems quieter than yesterday" moment needs a
`amixer cget` check before any other hypothesis.
