# XVF3800 48 kHz firmware — AEC + audio fidelity on the A10

Status: **PROMOTED 2026-06-04** → openspec change `xvf3800-48khz-audio-profile`
(`openspec/changes/xvf3800-48khz-audio-profile/`). The switching mechanism +
Safe-Mode-gated flash tooling are implemented (Groups 1–6, locally verified);
the firmware flash and the `tee-48k` vs `direct-48k` A/B are operator/hardware
steps (Group 7 / Migration Plan Phases 0–3). Archive this scratch note once the
A/B winner is recorded.

Previously: **UNBLOCKED 2026-06-03**, ready-for-agent. Seeed published the exact
`ua-io48-sqr` USB-mode bin we asked for in issue #19. Decision space pruned to
**three viable options** (below). The long history of dead approaches
(i2s-rewire, self-build, separate-DAC bypass) is tombstoned at the bottom.

Reported: 2026-05-17 · Reporter: mazda (follow-up from `wire-xvf3800-mic`)
Origin: <https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/issues/19>
Consolidates: `wire-xvf3800-when-it-arrives/02-48khz-output-for-spotify.md`

## The enabling event

On issue #19, @Wkstr (Seeed) published:

> `respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin`
> — *"built with the ua-io48-sqr configuration, exposing the XVF3800 as a
> 48 kHz stereo USB audio device … retaining ReSpeaker-specific features
> (LED ring control, mute button, onboard DAC). AEC remains fully
> functional."* (release v2.0.9, also adds `fixedbeamonoff`.)

In the repo at `xmos_firmwares/usb/respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin`.
Plain UA-mode DFU on the same USB cable — **no** i2s-rewire, XTC-Tools
self-build, or source reverse-engineering required. The firmware question is
closed; what remains is which playback/AEC topology we want.

## Problem (what we're actually trying to improve)

Two things, with different root causes:

1. **AEC during music is band-limited.** With the 16 kHz firmware the tee feeds
   the chip an AEC reference **downsampled 48k → 16k**, i.e. nothing above
   8 kHz. Loud music has lots of HF energy the reference can't represent, so the
   chip can't cancel that echo — same battlefield as the `PP_ECHOONOFF` / AGC
   wake-during-music work. A full-band (48k, 24 kHz Nyquist) reference is the
   fix the new firmware unlocks.
2. **Occasional audible glitches** from clock drift in the tee. The tee stitches
   **two clock domains** (Apple dongle xtal ≠ XVF xtal) together in software;
   the D6 drift-correction controller fights it, and its residual is the
   occasional glitch.

Note the reframe vs the original 2026-05-17 issue: **fidelity is already solved.**
The `audio-tee` daemon (shipped 2026-05-26) + dongle already deliver real 48 kHz
at the A10 speaker today. So this is now a **simplification + AEC-quality** play,
not a sound-quality-floor play.

## The three viable options

All three share the published firmware as the enabling event. **Crucially,
options 2 and 3 run on the *same* flashed `ua-io48` firmware** — you A/B between
them with host_vars only, no reflash. Only option 1 (full rollback) needs a DFU.

| | **1 — status quo / rollback** | **2 — tee + 48k AEC reference** | **3 — ReSpeaker DAC + native AEC** |
|---|---|---|---|
| Firmware | `ua-io16-sqr` (today) | `ua-io48-sqr` v2.0.9 | `ua-io48-sqr` v2.0.9 |
| Speaker (audible) | Apple dongle 48k | Apple dongle 48k *(unchanged)* | XVF onboard DAC → 3.5mm |
| AEC reference | XVF USB, **48k→16k downsampled** | XVF USB, **native 48k full-band** | **internal** (same clock as DAC) |
| Tee daemon | required | required (XVF branch passes 48k, no resample) | **deleted** |
| Clock domains | 2 (dongle + XVF) | 2 (dongle + XVF) | **1** |
| Audible drift glitch | present | **still present** (dongle path unchanged) | **gone by construction** |
| AEC during music | poor (band-limited ref) | **better** (full-band ref) | **best in theory** (native, single-clock) — unproven |
| Volume control | Dongle (`Headphone hw:CARD=Dongle`) | Dongle (unchanged) | moves to XVF (`Headphone` on `Array`) |
| `AEC_FAR_EXTGAIN` | manual / tee-side | manual / tee-side | auto-tracks host vol (User Guide §4.2.6) |
| Switch cost from flashed-48k | reflash 16k + host_vars | host_vars only | host_vars only |
| Risk | none (baseline) | low — audible path untouched | medium — new DAC, new vol path, unproven AEC |

### Reading the table

- **Option 1** is the do-nothing / escape hatch. It's also where we land if 2 and
  3 both prove worse. Keep it permanently available.
- **Option 2** is the low-audible-risk AEC win. The proven dongle→A10 path is
  untouched; only the reference goes full-band. Directly targets wake-during-music.
  **But it keeps the tee, two clocks, and the audible glitch** — it does not
  simplify the setup, it only improves AEC.
- **Option 3** is the only option that kills the glitch *and* deletes the tee
  daemon + dongle entirely. Maximum simplification and (in theory) best AEC. The
  cost: the audible path moves from the Apple dongle DAC to the on-board
  TLV320AIC3104 (quality unknown), volume control relocates, and the native AEC
  path is unproven on this board's `ua-io48` build.

### The key open question between 2 and 3

Does the audible glitch actually bother us enough to take on option 3's
audible-path risk? If the glitch is rare/tolerable, option 2 gives most of the
AEC benefit at near-zero audible risk. If the glitch is the thing we most want
gone, only option 3 removes it — and we accept re-proving the speaker DAC + AEC.
Because 2 ↔ 3 is a host_vars flip on one flashed firmware, **we don't have to
choose up front — flash once, then A/B both.**

## Constraint: one mic, so reversibility is mandatory

Only the production kitchen unit exists — no spare to de-risk on. Two
conservative decisions (explore session 2026-06-03):

- **Safe-Mode DFU recovery verified FIRST.** Before flashing 48k, prove the
  mute-held-at-boot DFU path by round-trip re-flashing the *current* 16k bin onto
  the kitchen unit. The flash script must refuse to flash 48k unless that
  round-trip logged green. Covers both the flash and the `save_configuration 1`
  brick risk (repo issue #8).
- **Reversible profile toggle.** A single host_var
  `xvf_audio_profile: tee-16k | tee-48k | direct-48k`, defaulting to `tee-16k`
  so nothing moves until flipped. `tee-48k` = option 2, `direct-48k` = option 3.

## The switch surface (mostly already host_vars)

`deploy/ansible/inventory/host_vars/radiobox-pi.yml` already centralizes it:

| host_var | `tee-16k` (opt 1) | `tee-48k` (opt 2) | `direct-48k` (opt 3) |
|---|---|---|---|
| firmware | ua-io16 | ua-io48 | ua-io48 |
| `audio_tee_enabled` | `true` | `true` | `false` (daemon off) |
| `wake_ack_device` | `plug_tee` | `plug_tee` | `plug_XVF3800` |
| `piper_output_device` | `plug_tee` | `plug_tee` | `plug_XVF3800` |
| `wake_chime_device` | `plug_tee` | `plug_tee` | `plug_XVF3800` |
| `resolver_playback_device` | `plug_tee` | `plug_tee` | `plug_XVF3800` |
| `librespot_alsa_device` | `plug_tee` | `plug_tee` | `plug_XVF3800` |
| `resolver_alsa_device` | `hw:CARD=Dongle` | `hw:CARD=Dongle` | `plug_XVF3800` |
| `wake_capture_device` | `plug_XVF3800` | `plug_XVF3800` | `plug_XVF3800` *(never changes)* |
| asound XVF dmix slave `rate` | `16000` | `48000` | `48000` |
| tee XVF branch resample | 48k→16k | **48k→48k (pass-through)** | n/a |
| AEC ref delay (tee XVF_DELAY) | ~70 ms | ~70 ms (re-cal) | n/a (internal) |

`wake_capture_device` is always the XVF mics. In `direct-48k` the whole
`radiobox-audio-tee` Quadlet unit + dongle fall out of the graph.

## Order of operations

```
PHASE 0 — prove the net (before touching 48k)
  1. Archive known-good: xvf_host VERSION/BLD_MSG (expect ua-io16-sqr v2.0.6) + full config dump
  2. Obtain exact matching 16k restore bin
  3. Practice Safe Mode: hold mute @ boot → dfu-util -l sees DFU endpoint →
     re-flash SAME 16k bin → device returns identical.  ← GATE. Not green ⇒ STOP.

PHASE 1 — flash once
  4. dfu-util -R -e -a 1 -D respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin

PHASE 2 — A/B options 2 and 3 (host_vars only, no reflash between them)
  5. xvf_audio_profile → tee-48k ; make deploy-pi ; re-cal AEC ref delay
     → verify wake loop, A/B listen, run bleed/double-talk test
  6. xvf_audio_profile → direct-48k ; make deploy-pi
     → verify wake loop + 48k playback, A/B listen, run bleed/double-talk test
  7. Pick the winner. If both worse than baseline → PHASE 3.

PHASE 3 — rollback path (only if needed)
  8. xvf_audio_profile → tee-16k ; re-flash 16k bin ; make deploy-pi
```

## Open unknowns (genuine, not formalities)

- **Native AEC on the real `ua-io48` build is unproven on this board.** Single-clock
  theory says option 3 beats the 70 ms-stitched tee, but Phase 2 is a real test.
- **TLV320AIC3104 DAC quality (option 3) vs the Apple dongle DAC is unknown.** The
  reason fidelity feels solved today is partly the dongle; option 3 swaps it out.
- **`AEC_FAR_EXTGAIN` auto-tracks host volume in UA mode** — interacts with the
  `project_dongle_volume_and_aec_gain` finding (volume changes now disturb AEC
  gain, where before they didn't on the dongle path).
- **`save_configuration 1` brick risk** (repo issue #8) applies to the AEC re-tune
  step too; Safe Mode net covers it.
- **Wake-word model:** OWW still gets 16k via the plug downsample (same as today's
  tee XVF branch), so no retrain — but re-baseline arm's-length confidence since
  the mic→DSP path changed.

## Device intel from the live Pi (`xvf_host` reads, 2026-05-19) — still valid

| Command | Value |
|---|---|
| `VERSION` | `2 0 6` |
| `BLD_MSG` | `ua-io16-sqr` |
| `BLD_MODIFIED` | `TRUE` (Seeed-patched fork) |
| `USB_BIT_DEPTH` | `16 16` |
| `AEC_NUM_MICS` | `4` |
| `AEC_NUM_FARENDS` | `1` (AEC pipeline alive) |
| `AEC_MIC_ARRAY_TYPE` | `2` (squarecular — matches `-sqr`) |
| `/proc/asound/Array/stream0` | playback+capture both `Rates: 16000`, S16_LE, 2ch |
| Control endpoint | USB interface 3, vendor class |

This is the known-good restore point for Phase 0.

## Next step

Promote to an OpenSpec change: the reversible three-way `xvf_audio_profile`
toggle + a safe-mode-gated flash script, defaulting to `tee-16k`. The tee daemon
stays in tree (deprecated only if option 3 wins) so options 1 and 2 remain live.

---

## Tombstone — dead approaches (kept for the institutional why, not the detail)

All superseded by the published `ua-io48-sqr` bin or established as strictly
worse. Do not re-open without new information.

- **i2s firmware mode + Pi GPIO rewire** (`xmos_firmwares/i2s/`, `i2s_master`).
  Mutually exclusive with USB mode; loses `hw:CARD=Array`, needs 7 jumper wires
  into the empty XIAO socket, a custom Pi dtoverlay (Pi as I2S slave), an ALSA
  card rename, and a USB→I2C control-tool switch. Hardware mess in a fixed
  install. **Dead** — the USB-mode 48k bin gives 48k with none of this.
- **Self-build `ua-io48-sqr` from XMOS source.** `BLD_MODIFIED=TRUE`; Seeed's
  fork (LED ring, mute button, TLV320AIC3104 init, board GPIO) is private and
  hash `4711e91…` is on no public repo. Would mean reverse-engineering Seeed's
  patches on clean XMOS `sw_xvf3800` + XTC Tools. **Dead** — Seeed shipped the
  bin, so there's nothing to build.
- **Separate USB DAC for playback only, chip bypassed entirely.** Kills the AEC
  reference (chip never sees what the external DAC plays) → wake loop degrades
  exactly when the radio is on. **Dead.** (The *tee'd* variant that keeps the
  chip's reference is option 1/2, not this.)
- **6-channel raw USB firmware + host-side AEC.** Wrong tier of effort for a
  fidelity/AEC bump; also the `Wkstr/...@v2.0.10` beta fork exposes 6ch USB which
  is incompatible with the 2ch stereo we (and the Poly-VC requesters) want. **Dead.**
- **Move music to a separate Spotify Connect endpoint.** Reverses the
  `project_kitchen_spotify_account` decision to make the Pi the music endpoint.
  **Dead.**

### Sources

- Issue #19 (the request + Seeed's firmware drop): <https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/issues/19>
- Firmware bin: `xmos_firmwares/usb/respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin`
- Seeed wiki: <https://wiki.seeedstudio.com/respeaker_xvf3800_introduction/>
- XMOS XVF3800 User Guide v3.2.1 §2.2 (build flags), §4.2.6 (`AEC_FAR_EXTGAIN` in UA mode)
- `save_configuration 1` brick warning: repo issue #8
