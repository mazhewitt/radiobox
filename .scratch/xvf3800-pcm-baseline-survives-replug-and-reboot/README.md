# XVF3800 PCM baseline doesn't survive replug or reboot

Status: needs-triage
Filed: 2026-05-17
Source: §12.4 setup on the kitchen Pi after replug + reboot

## What

`xvf3800_init` Ansible role sets `amixer -c Array cset numid=5/6 30` (= 50%
PCM baseline) at deploy time. The setting is NOT persisted in device flash
and the role only runs on `make deploy-pi`. Two scenarios reset the
baseline to the USB-Audio-Class default of ~62% (-23 dB):

1. **Replug** of the USB cable (different port or same port). Triggers a
   fresh ALSA enumeration. Containers also need a restart to refresh their
   `/dev/snd` views and clear any stale dmix SHM segments.
2. **Reboot** of the Pi. xvf3800_init only fires on Ansible deploy, not boot.

Observed on the kitchen Pi 2026-05-17 during §12.4 setup: a USB port move
+ reboot landed PCM back at 62%, leaving the family with a louder absolute
SPL than the calibrated baseline (and ~4 steps of "louder" headroom
instead of ~5).

## Why it matters

The §D9 unified-volume design depends on a predictable PCM baseline so
"louder"/"quieter" voice commands behave consistently across reboots. If
PCM drifts to 62% on every boot, lab-calibrated loudness numbers
(§12.14 measurement) will be invalidated by the next reboot.

The role README already mentions this gap:

> "a separate udev rule (still a TODO; see role README) is the right
>  long-term fix for surviving hot-plug"

This issue is that TODO, escalated by the §12 lab work.

## Where the fix should go

A udev rule that fires on `ACTION=="add"` for VID:PID 2886:001a, running
the same `amixer -c Array cset numid=5/6 30` as the role. Drop into
`/etc/udev/rules.d/` via the `xvf3800_init` role, alongside the existing
xvf_host install. The rule covers both replug AND boot-time enumeration.

For belt-and-suspenders, also call the udev RUN script from a systemd
oneshot unit ordered after `sys-subsystem-sound-card2.device`, so a
boot-time race where amixer fires before the rule binds doesn't leave
the baseline wrong.

## Workaround until fixed

After any replug or reboot:

```bash
ssh radiobox-pi 'sudo amixer -c Array cset numid=5 30 >/dev/null && sudo amixer -c Array cset numid=6 30 >/dev/null'
```

Replug also requires restarting audio containers (resolver at minimum;
librespot and piper sometimes) to refresh `/dev/snd` bindings.

## Out of scope for §11 / §13

§13 in the OpenSpec change closes the immediate "amixer fails on
plug_XVF3800" bug. Reboot/replug survival is a separate concern about
the deployment automation, not the dispatch path.
