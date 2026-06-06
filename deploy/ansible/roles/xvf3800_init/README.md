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
- Hot-plug persistence of the PCM playback volume. The role re-applies
  `amixer cset numid=5/6` on every deploy, but the device resets numid 5 to
  the USB-Audio-Class default (~37) on every USB enumeration, not just on
  reboot. A first attempt at a udev rule (and even the stock
  `90-alsa-restore.rules`) does NOT win: hardware testing on the kitchen Pi
  (2026-06-06) showed the XVF3800 firmware re-asserts 37 at the *tail end* of
  enumeration, after both the udev `add` rule and `alsactl restore` have run.
  Once settled the value is stable, so the fix needs a *delayed/retried* apply
  (e.g. `systemd-run --no-block` from the udev add running an
  `amixer cset` retry loop over ~10 s). Tracked in
  `.scratch/xvf3800-pcm-resets-on-usb-enum/`.
