# XVF3800 48 kHz firmware flash for audio fidelity on the A10

Status: needs-triage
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
