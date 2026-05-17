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

## Prerequisite: install `xvf_host` on the Pi

`xvf_host` is the XMOS host-control CLI shipped in Seeed's reference repo.
Seeed publishes **prebuilt arm64 binaries** for the Pi 5 alongside their
companion `.so` files and `transport_config.yaml` — no source build is
needed. Install once per host:

```bash
# On the Pi
cd /tmp
git clone --depth 1 https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY.git
cd reSpeaker_XVF3800_USB_4MIC_ARRAY/host_control/rpi_64bit

# The binary needs its companion .so files and transport_config.yaml in the
# same directory as itself, so install the whole bundle under /usr/local/lib
# and front it with a launcher on PATH.
sudo rm -rf /usr/local/lib/xvf_host /usr/local/bin/xvf_host
sudo mkdir -p /usr/local/lib/xvf_host
sudo cp -a . /usr/local/lib/xvf_host/
sudo chmod 0755 /usr/local/lib/xvf_host/xvf_host \
                /usr/local/lib/xvf_host/xvf_i2c_dfu \
                /usr/local/lib/xvf_host/*.so

printf '%s\n' '#!/bin/sh' 'exec /usr/local/lib/xvf_host/xvf_host "$@"' \
    | sudo tee /usr/local/bin/xvf_host >/dev/null
sudo chmod 0755 /usr/local/bin/xvf_host
```

Verify access (must be sudo — USB control requires root):

```bash
sudo xvf_host VERSION
# Expected: "VERSION 2 0 6" (or whatever firmware version ships)
```

The role's `xvf3800_init_xvf_host_bin` default points at
`/usr/local/bin/xvf_host` (the launcher); override in host_vars or via `-e`
if you install elsewhere.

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
  pinned (after first hardware install), wire a register + diff that
  writes only when the device value differs and saves only when at least
  one write actually happened.
- Automated install of `xvf_host` from source — currently a manual
  prerequisite per-host. Worth automating once we've validated the build
  pattern on the Pi.
