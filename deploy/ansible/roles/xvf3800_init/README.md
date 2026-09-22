# xvf3800_init

Applies and persists the on-chip AEC tuning baseline for the ReSpeaker XMOS
XVF3800 4-mic array. Invoked from `update.yml`; self-skips on hosts where
the device isn't plugged in.

## What it does

1. Looks up the XVF3800 by USB VID:PID (`2886:001a`).
2. If not present (or `xvf3800_init_enabled: false`), short-circuits with a
   debug message — the role is safe to include on all hosts.
3. If present, applies each parameter in `xvf3800_init_baseline` via
   `xvf_host` over USB.
4. Calls `xvf_host save_configuration 1` to persist to device flash, so
   the tuning survives unplug/replug independent of Pi reboots.

The role does **not** install `xvf_host` itself — see the prerequisite
section below.

## Single-owner enforcement: masking the host-session PipeWire

On Pi targets the role also makes the `radiobox-pipewire` container the **sole
owner** of the XVF card (change `pipewire-single-owner-xvf`). The XVF's USB PCM is
exclusive-open per direction, but the Pi runs a **second** PipeWire — the host
login-session stack (`pipewire`/`pipewire-pulse`/`wireplumber`, run as the
UID-1000 service user, auto-started by an autologin console session on
`seat0`/`tty1`). After any reboot or USB re-enumeration the two daemons race for
the card; when the host session wins, the container engine spin-loops on
`front:2c/2p: No such device` (or holds a `kitchen` sink it can never open) and
**every play hangs or goes silent while the graph reports success** — total
kitchen-audio loss. Diagnosed and mitigated live on `radiobox-pi` 2026-06-14.

The role neutralizes the host stack by **masking** its units for the service user
(`xvf3800_init_service_user`, default `ansible_user`): it drops
`~/.config/systemd/user/<unit> → /dev/null` symlinks — exactly what `systemctl
--user mask` produces, but without needing a live user D-Bus session at provision
time. The masked set is `xvf3800_init_masked_pipewire_units` (canonical copy in
`group_vars/pi.yml`). The **`.socket` units are included on purpose**: without
them, socket-activation revives the daemon and the race returns. A best-effort
`systemctl --user stop` gives immediate effect on an already-running box; the mask
guarantees it stays down on the next session/reboot. (We deliberately do **not**
`loginctl terminate-user` — Ansible connects over SSH as that same user.)

This is gated on XVF presence, so non-XVF hosts (the dev VM, a legacy C50 Pi) are
untouched. The `verification` role asserts the units stay `masked` and that no
service-user process holds the XVF card, failing the deploy if the contention ever
reappears.

> **Rollback:** `systemctl --user unmask pipewire.service pipewire-pulse.service
> wireplumber.service pipewire.socket pipewire-pulse.socket` (or delete the
> `→ /dev/null` symlinks under `~/.config/systemd/user/`) and reboot. The Pi is
> headless, so masking the host-console audio has no user-facing cost — all audio
> is in the container.

> **Not included here:** the udev self-heal that restarts the engine on a
> *contention-free* re-enumeration wedge (design D4) is deferred to
> `.scratch/xvf-udev-self-heal-producer-resync/` pending a producer-resync
> measurement.

## `xvf_host` install (automatic)

Installed automatically when the XVF3800 is detected, idempotent via
`creates:`. The role pulls the prebuilt arm64 bundle from Seeed's
[reference repo](https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY)
(`host_control/rpi_64bit/`), drops it under `/usr/local/lib/xvf_host/`,
and installs a small launcher at `/usr/local/bin/xvf_host`. The binary
needs its companion `.so` files and `transport_config.yaml` in the same
directory; the launcher handles that.

Verify manually (must be sudo — USB control requires root):

```bash
sudo xvf_host VERSION
# Expected: "VERSION 2 0 6" (or whatever firmware version ships)
```

The role's `xvf3800_init_xvf_host_bin` default points at
`/usr/local/bin/xvf_host`; override in host_vars or via `-e` for tests.

## Tuning values

Defaults in `defaults/main.yml` are the Seeed factory baseline plus our
host-output-volume pin. Two parameters are most likely to need post-install
tuning:

- `AUDIO_MGR_SYS_DELAY` — compensates for host-side playback latency (mpv
  buffer + ALSA latency, typically 50-200 ms) before the audio reaches the
  AEC reference. If radio bleeds into wake captures during music playback
  (`.scratch/preroll-radio-bleed-needs-aec/`), increase this. Default 12.
- `AUDIO_MGR_REF_GAIN` — matches the AEC reference signal level to the
  playback level hitting the speaker. Adjust if AEC over-cancels (user
  voice gets thin) or under-cancels (residual music bleeds through).

Re-run `update.yml` after editing `defaults/main.yml` to push the new
baseline; the role will re-apply and re-save.

## TODO

- Read-modify-only-if-changed: today the role unconditionally writes every
  parameter and flashes on every play. The XVF3800's set-commands are
  no-ops when the value matches, so this is safe, but the flash write is
  not free in terms of wear. Once `xvf_host`'s read-output format is
  pinned, wire a register + diff that writes only when the device value
  differs and saves only when at least one write actually happened.

## Hot-plug persistence of the PCM playback volume

The device resets numid 5 to the USB-Audio-Class default (~37) on every USB
enumeration, not just on reboot — and the firmware re-asserts it at the
*tail end* of enumeration, after both a udev `add` rule and `alsactl
restore` have run (proven on the kitchen Pi 2026-06-06; a settled value is
stable). The role therefore installs `radiobox-xvf3800-pcm-restore.service`,
a oneshot fired by `86-radiobox-xvf3800-replug.rules` on every XVF sound-card
add event, which re-applies `xvf3800_init_pcm_baseline` to numid 5 and
`xvf3800_init_pcm_out_gain` (60) to numid 6 every 2 s for ~12 s so the last
write lands after the firmware's late reset. numid 6 is the DAC/line-out
path gain, not a volume knob — it must stay at 60 or the whole audible
chain is attenuated below every volume control (2026-07-12).
Verified by `verify.sh` Probe XVF3 (mechanism only — the firmware race
itself needs a physical replug). Note this restores the *baseline*, not a
user-set volume level (the resolver keeps no volume state). History in
`.scratch/archive/xvf3800-pcm-resets-on-usb-enum/`.
