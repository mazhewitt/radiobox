# XVF3800 48 kHz firmware flash for audio fidelity on the A10

Status: shelved — blocked on Seeed response to <https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/issues/19> (filed 2026-05-19). Real path is a `ua-io48-sqr` rebuild of the (Seeed-modified) XMOS UA firmware; we can't build it ourselves because `BLD_MODIFIED=TRUE` and Seeed's patches aren't published. See "Update 2026-05-19" + "Second update 2026-05-19" at the bottom for the full corrected scope and the live-device intel that drove the issue.

**Stopgap branch:** [`xvf3800-tee-aec-reference-external-dac-playback`](../xvf3800-tee-aec-reference-external-dac-playback/README.md) explores tee'ing the USB-OUT stream — chip keeps the AEC reference, an external USB-C DAC carries the actual 48 kHz acoustic playback to the A10. Distinct from the dismissed "separate USB DAC for playback only" alternative below; see that issue for the architecture and the click-track calibration plan.
Reported: 2026-05-17
Reporter: mazda (follow-up from `wire-xvf3800-mic` lab-bench validation)
Supersedes / consolidates:
[`wire-xvf3800-when-it-arrives/02-48khz-output-for-spotify.md`](../wire-xvf3800-when-it-arrives/02-48khz-output-for-spotify.md)
(originally raised for Spotify; now broader — applies to all music).

## Problem

The XVF3800's default USB firmware (XMOS UA, the one we shipped in
`wire-xvf3800-mic`) runs the whole audio pipeline at **16 kHz / S16_LE**.
That was confirmed via `arecord --dump-hw-params hw:CARD=Array,DEV=0`
on 2026-05-17. Everything the Pi sends gets resampled to 16 kHz at the
ALSA plug → dmix boundary before reaching the device's 3.5 mm jack.

The A10 MkII W is genuinely capable (BMR tweeter + woofer + passive
radiators) and 16 kHz playback is audibly muddy on music — even on BBC
talk content during the lab test the high-frequency content was thin.
Speech (Piper TTS, canned acks) tolerates 16 kHz fine; music and
voice-of-Radio-4-style content do not.

## Proposed fix

DFU-flash the **i2s / Home Assistant firmware variant** that Seeed
ships in [`xmos_firmwares/i2s/`](https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/tree/master/xmos_firmwares).
That variant runs at **48 kHz / 2-channel** and routes the USB-IN
audio through the on-board I2S DAC to the 3.5 mm jack — same physical
output we're using today, just at the higher rate.

DFU command per Seeed's docs:
```
sudo dfu-util -R -e -a 1 -D respeaker_xvf3800_i2s_dfu_firmware_v1.0.x.bin
```

## Open questions

- Does the i2s firmware still expose USB capture (the wake-word loop
  depends on it)? The wiki says yes (it's still a USB device) but
  the channel layout might differ. Validate before flashing.
- AEC tuning (`AUDIO_MGR_SYS_DELAY`, `AUDIO_MGR_REF_GAIN`) may need
  re-fitting at the new rate — re-run task 5.4 of `wire-xvf3800-mic`
  after the flash.
- `satellite/etc/asound.conf` dmix slave is currently
  `format S16_LE, rate 16000, channels 2`. With 48 kHz firmware the
  slave should match — that's another atomic change.
- Issue [#8 on Seeed's repo](https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/issues/8)
  warns that `save_configuration 1` can corrupt the device into a
  state where only Safe Mode (mute-held-at-boot) DFU recovers it.
  Confirm Safe Mode procedure works on our unit BEFORE flashing.

## Acceptance

- Music played via librespot or mpv through the new firmware is
  audibly fuller than the 16 kHz baseline.
- Wake-word loop still fires at confidence ≥0.85 from arm's length
  (no regression vs the 16 kHz baseline captured 2026-05-17).
- `make verify-pi` still green on all 48 probes.

## Risk

- Brick: low if Safe Mode is verified working in advance, but
  non-zero. DFU flashes are not free.
- Test session length: probably ~30 min including re-tune of AEC
  params and re-running the bleed test from `preroll-radio-bleed-needs-aec`.

## Update 2026-05-19 — corrected scope after Seeed-docs dig

The "Proposed fix" / "Acceptance" / "Risk" sections above assume the
i2s firmware is a drop-in 48 kHz USB upgrade on the same physical
USB cable. **That is wrong.** Source check against Seeed wiki + repo +
CNX-Software write-up:

- **There is no 48 kHz USB firmware for the XVF3800.** All USB-mode
  firmware variants (the `xmos_firmwares/usb/` tree, currently v2.0.5
  through v2.0.8) cap at 16 kHz / S16_LE / 2ch. The on-device hard
  ceiling for USB Audio Class is 16 kHz; CNX-Software quotes it as
  "Maximum Sampling Rate – 16Khz" for the on-board speaker output.
- **The i2s firmware (`xmos_firmwares/i2s/`) is a different operating
  mode entirely, not a higher-rate USB mode.** Seeed wiki:
  "Dual Operation Modes: USB plug-and-play mode … and INT-Device
  (I2S) mode for integration with embedded systems — configurable
  via USB or I2C commands by switching the firmware accordingly."
  Pick one — they are mutually exclusive.
- The 48 kHz `i2s_master` firmware variant is designed for the chip
  to talk **I2S** to a host (XIAO ESP32-S3, ESPHome boards). After a
  flash, `hw:CARD=Array` disappears, `plug_XVF3800` aliases break,
  wake-loop USB capture device is gone. Audio has to be re-routed
  through the Pi's I2S GPIO pins instead.

### What the fix actually requires

This is a hardware re-wiring project, not a firmware flash:

1. **Jumpers (the cheap bit).** The XVF3800 board's XIAO ESP32-S3
   socket breaks out the chip's I2S + I2C + reset signals at standard
   2.54 mm pitch. With no XIAO fitted, jumper wires from the socket
   pads to the Pi 5 GPIO header — ~7 wires (BCLK, LRCLK, DATA_RX,
   DATA_TX, SDA, SCL, GND) at minimum.
2. **Pi 5 as I2S slave.** Chip is master at 48 kHz (firmware filename
   includes `i2s_master`). Pi must consume external BCLK/LRCLK,
   which most stock dtoverlays don't do — need a custom overlay,
   probably built on `simple-audio-card` with `bitclock-master` and
   `frame-master` set to the codec side.
3. **ALSA stack rewrite.** Whole XVF3800 block in
   `satellite/etc/asound.conf` (lines 116–168) becomes a different
   ALSA card name; all `wake_capture_device` /
   `piper_output_device` / `librespot_alsa_device` /
   `wake_chime_device` / `resolver_playback_device` host_vars
   re-point in lockstep.
4. **Control-path switch from USB to I2C.** `xvf_host` over USB is
   the current AEC tuning surface (`xvf3800_init` role). In i2s
   firmware mode the chip's USB enumeration is almost certainly gone
   entirely (unverified). Seeed ship `xvf_i2c_dfu` in the same
   bundle — that's the i2c counterpart, but the role's "set
   AUDIO_MGR_* + save_configuration 1" sequence needs rewriting
   against the i2c tool.
5. **DFU recovery verification before any flash.** If USB-class is
   gone, Safe Mode (mute-held-at-boot) DFU is the only un-brick
   path. Plausible that DFU rides a separate USB interface that
   survives the mode switch, but **not confirmed on our unit**.

### Cheap experiment that settles most of the uncertainty

If a spare XVF3800 is available (NOT the kitchen one):

1. Flash spare with `respeaker_xvf3800_i2s_master_dfu_firmware_v1.0.5_48k.bin`.
2. Plug into laptop USB, no other wiring.
3. `lsusb` — does it still enumerate at all? `dfu-util -l` — does
   the DFU control endpoint stay alive?
4. Hold mute, replug — does Safe Mode DFU come up cleanly?
5. `arecord -L` / `arecord --dump-hw-params` — is there ANY USB
   audio device left, or is the chip strictly I2S-only over USB
   control?

That 20-minute test answers the brick-recovery question, the
control-path question, and the "do we lose USB entirely" question
in one go. Run it before allocating a weekend.

### Why this is shelved, not promoted

- Hardware mess: 7 jumper wires from the kitchen Pi GPIO header
  into an empty XIAO socket on the XVF3800 board is a real cabling
  mess in a fixed install.
- The cheap fix (firmware-only) doesn't exist — the actual fix is
  a half-day of dtoverlay/ALSA/control-tool work *after* the spare
  unit experiment de-risks it.
- A10's 16 kHz path is "audibly muddy on music" but not broken;
  speech and BBC talk are fine. The kitchen is voice-first; music
  is the secondary use case.
- Better-rested weekend job. Don't graft this onto a weekday
  iteration cycle.

### Alternatives previously dismissed — re-confirmed dead

- **Separate USB DAC for playback only (chip bypassed entirely).**
  Kills the on-chip AEC reference: chip never sees what the external
  DAC plays, so AEC has nothing to subtract during playback. Wake
  loop degrades exactly when the radio is on. — Note: the variant
  where the USB-OUT stream is *tee'd* (chip still receives the
  digital audio as AEC reference, dongle drives the speaker) is
  materially different and is tracked separately in
  [`xvf3800-tee-aec-reference-external-dac-playback`](../xvf3800-tee-aec-reference-external-dac-playback/README.md).
  Clock-drift question still open there.
- **6-channel raw USB firmware + host-side AEC.** Wrong tier of
  effort for a fidelity bump.
- **Move music to a separate Spotify Connect endpoint.** Reverses
  the recent `project_kitchen_spotify_account` decision to make the
  Pi the music endpoint.

### Sources for the corrected understanding

- Seeed wiki: <https://wiki.seeedstudio.com/respeaker_xvf3800_introduction/>
- Seeed wiki (XIAO ESP32-S3 I2S test): <https://wiki.seeedstudio.com/respeaker_xvf3800_xiao_i2s/>
- CNX-Software product feature: <https://www.cnx-software.com/2025/07/29/respeaker-xmos-xvf3800-4-mic-array-board-features-esp32-s3-module-works-over-usb/>
- DeepWiki summary: <https://deepwiki.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY>
- Repo firmware tree: <https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/tree/master/xmos_firmwares>

## Second update 2026-05-19 — the actual path: `-io48` UA firmware rebuild

Both the original "flash and edit dmix" plan and the i2s-rewire alternative
are wrong/dead. The XMOS upstream framework natively supports a 48 kHz
UAC2 build of the existing USB-mode firmware — Seeed simply chose to
publish only the 16 kHz build.

From the **XMOS XVF3800 User Guide v3.2.1, §2.2 Table 2.1 "Build
configuration settings for UA":**

| Option           | Values         | Description |
|------------------|----------------|-------------|
| USB sample rate  | `-io16 / -io48`| "to choose between a 16 kHz or 48 kHz rate for the USB rate. Input and output rates must be the same. This setting is only used in UA configurations." |
| Mic topology     | `-sqr / -lin`  | squarecular or linear array |
| Audio output     | `-spatial`     | stereo speaker location indicator (optional) |
| I/O expander     | `-io-exp`      | XK-VOICE-SQ66 I2C-to-IO expander (almost certainly needed for ReSpeaker board) |

And per §4.2.6, in the UA variant: "when the host sets the output
volume, the AEC_FAR_EXTGAIN is internally set to be the same as the
gain set by the host, so the user shouldn't need to set this command
externally." — AEC reference is wired transparently in UA mode at any
build rate.

### Why this beats both earlier ideas

- vs original "DFU-flash an existing 48k UA build" — there is no
  prebuilt 48k UA `.bin`. Seeed only ships `-io16` builds in their
  `xmos_firmwares/usb/` directory. We have to build it.
- vs i2s rewire — no cabling, no Pi dtoverlay, no ALSA card rename,
  no custom control tool. AEC stays in UA mode where the framework
  handles the reference signal automatically. (i2s mode can also do
  AEC per User Guide §2.4.1 "By default the system uses the left
  channel (channel 0 on I2S) as the AEC reference signal", but
  Seeed's published i2s build is positioned for the ESP32-S3 / HA
  integration pattern where the host runs AEC — unverified whether
  on-chip AEC is even enabled in their build.)
- vs custom xC firmware to splice an SRC into the AEC reference path
  — already handled by XMOS framework; no source modification
  needed beyond the build target string.

### What the rebuild plan actually looks like

1. **Get XMOS XVF3800 release package source.** Available from XMOS
   under click-through licence. Includes `sources/app_xvf3800/` plus
   `sources/modules/fwk_xvf/` and the rest of `fwk_voice` (parts of
   which are already public at <https://github.com/xmos/fwk_voice>).
2. **Install XTC Tools.** Free download, supports Windows/macOS/Linux.
3. **Reproduce Seeed's hardware config.** This is the friction
   point. The XK-VOICE-SQ66 dev board and the ReSpeaker board differ
   in: TLV320AIC3104 DAC I2C address, mute LED GPIO, mute button
   GPIO, possibly clock crystal layout. Seeed's published `v2.0.x`
   firmware has these constants baked in. We either:
   - File an issue at <https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY>
     asking Seeed to publish a `-io48` build or release their HW
     constants block. Cheap first move.
   - Or reverse-derive constants from the board schematic +
     `xmos_firmwares/usb/respeaker_xvf3800_usb_dfu_firmware_v2.0.x.bin`
     by diffing against an upstream build. More work.
4. **Build with `-io48`.** Probably also `-io-exp` and `-sqr` per
   ReSpeaker board topology.
5. **DFU flash.** `dfu-util -R -e -a 1 -D application_xvf3800_ua-io48-sqr-io-exp.bin`
6. **`satellite/etc/asound.conf`: dmix_XVF3800 slave** `rate 48000`
   (one-liner, line 134). The plug layer above dmix already accepts
   any input rate; only the slave needs to match the chip's new
   native rate.
7. **Sounddevice / wake loop side: no Python change.** Plug layer
   resamples 48k chip → 16k for OpenWakeWord automatically (it
   already does the inverse downsample today).
8. **AEC retune.** AUDIO_MGR_SYS_DELAY may shift slightly (clock
   domain changed; mpv/Piper buffering math is the same on host
   side but chip-side pipeline rate is different).
9. **`make verify-pi`** + arm's-length wake-confidence baseline +
   A/B Spotify/Radio3 listen.

### Order-of-magnitude effort estimate (revised)

| Phase | Time | Risk |
|-------|------|------|
| File Seeed issue, wait for response | days, but ~0 of our time | None |
| If Seeed publishes `-io48`: DFU flash + dmix edit + retune | evening | Standard DFU brick risk |
| If we build ourselves: XTC Tools setup + reverse Seeed constants + first build | half day to a day | Low if -io16 round-trip-builds first as sanity check |
| End-to-end verify on Pi | half day | None new |

Best case: a Wednesday evening once Seeed responds.
Worst case: a weekend self-build, still much smaller than the
i2s-rewire path.

### Concrete first action (when un-shelving)

### Intel from the live Pi (`xvf_host` reads, 2026-05-19)

Read directly from the deployed XVF3800 on the kitchen Pi:

| Command            | Value                                      |
|--------------------|--------------------------------------------|
| `VERSION`          | `2 0 6`                                    |
| `BLD_MSG`          | **`ua-io16-sqr`** ← build target string    |
| `BLD_HOST`         | `NA`                                       |
| `BLD_REPO_HASH`    | `4711e91ead2eaf956e1730a524ec8384e38569d3` |
| `BLD_MODIFIED`     | **`TRUE`** ← Seeed has patched the source  |
| `USB_BIT_DEPTH`    | `16 16` (IN 16, OUT 16)                    |
| `AEC_NUM_MICS`     | `4`                                        |
| `AEC_NUM_FARENDS`  | `1` (AEC pipeline alive)                   |
| `AEC_MIC_ARRAY_TYPE` | `2` (squarecular — matches `-sqr`)       |
| `/proc/asound/Array/stream0` | playback + capture both `Rates: 16000`, S16_LE, 2ch |
| Control endpoint   | USB interface 3, vendor class              |

**What this tells us about the rebuild target:** swap `-io16` → `-io48`,
keep `-sqr`, no other flags. Build string is exactly `ua-io48-sqr`.

**What this tells us about feasibility:** `BLD_MODIFIED=TRUE` means Seeed
built from a privately modified fork of XMOS `sw_xvf3800`. Their patches
almost certainly include LED-ring driver (LED_EFFECT / LED_RING_COLOR
are not standard XMOS commands), mute button handler, TLV320AIC3104
DAC init, and ReSpeaker board GPIO mapping. None of which are
published. Reproducing these on clean upstream is reverse-engineering
work that doesn't pay off.

Verified separately: XMOS does NOT publish `sw_xvf3800` on public
GitHub (only `fwk_voice` and `host_xvf_control` + vocalfusion setup
helpers). XMOS source is click-through release-package only; Seeed's
modified fork is private. Hash `4711e91…` is not on any public repo.

### Conclusion: only realistic path is to ask Seeed

File this on <https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/issues>:

> **Publish a `ua-io48-sqr` build alongside the existing `ua-io16-sqr` firmware**
>
> The XMOS XVF3800 framework (User Guide v3.2.1 §2.2 Table 2.1)
> documents `-io48` as a supported UA build target with full AEC
> support — `AEC_FAR_EXTGAIN` is wired transparently in UA mode at
> any rate (§4.2.6). The currently published
> `respeaker_xvf3800_usb_dfu_firmware_v2.0.x.bin` caps USB Audio
> Class at 16 kHz, which makes the on-board TLV320AIC3104 DAC
> operate at 8 kHz audio bandwidth on music content.
>
> On the kitchen install, reading directly from the device:
> ```
> BLD_MSG       = ua-io16-sqr
> BLD_REPO_HASH = 4711e91ead2eaf956e1730a524ec8384e38569d3
> BLD_MODIFIED  = TRUE
> ```
> i.e. the published firmware is a modified build of an XMOS source
> revision that is not available on public GitHub. So community
> rebuilds with `-io48` are not feasible from upstream alone — they'd
> miss the ReSpeaker-specific LED ring control, mute button handling,
> and TLV320AIC3104 init.
>
> Would Seeed be willing to:
>   1. Publish a parallel `respeaker_xvf3800_usb_dfu_firmware_v2.0.x_48k.bin`
>      built with `ua-io48-sqr` flags from the same source tree, or
>   2. Release the source patches applied on top of clean XMOS
>      `sw_xvf3800` so community builds can produce `-io48` firmware?

If (1), the work on the Radiobox side collapses to: DFU flash + one
dmix slave rate edit + AEC re-tune. Likely a Wednesday evening.

If (2), it's a self-build weekend with XTC Tools + Seeed's patch on
clean XMOS source.

If neither, this stays shelved indefinitely or we revisit the
hardware-rewire/separate-DAC routes (both of which we've already
established are worse).
