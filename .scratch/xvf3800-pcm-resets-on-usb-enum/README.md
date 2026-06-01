# XVF3800 PCM playback level resets to UAC default on USB enumeration

Status: ready-for-agent
Reported: 2026-05-31
Reporter: mazda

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
