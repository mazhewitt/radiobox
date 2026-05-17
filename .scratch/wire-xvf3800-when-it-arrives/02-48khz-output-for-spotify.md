# XVF3800 48 kHz output mode — needed for Spotify

Status: needs-triage

## Problem

The XVF3800's default USB firmware runs the whole pipeline at 16 kHz
(input and output). That's fine for the wake loop, Piper TTS, canned
acks, and even BBC radio streams. It is **not** fine for Spotify:
librespot delivers 44.1 kHz Ogg/Vorbis, and downsampling to 16 kHz at
the ALSA boundary will be audibly muddy on the A10 MkII W
(BMR tweeter + woofer + passive radiators — a speaker that's actually
good enough to expose the loss).

## What's needed

Move the XVF3800 to a 48 kHz output firmware so ALSA can resample
Spotify's 44.1 kHz → 48 kHz (cheap, near-lossless) instead of
44.1 kHz → 16 kHz (lossy and audible).

Two known firmware variants run at 48 kHz:

- **Home Assistant variant** — 48 kHz, plug-and-play. Likely the
  right pick. Need to check it still exposes the 2-channel processed
  output (left = beamformed AEC, right = ASR-tuned) on USB, since the
  wake loop depends on that.
- **6-channel raw variant** — 48 kHz, 4 mics + 2 reference. Overkill
  for our pipeline; only worth it if we ever move beamforming/AEC to
  the host.

Flashing is via `dfu-util` (Seeed publishes the .dfu blobs in their
GitHub repo).

## Open questions

- Does the 48 kHz HA firmware still expose the AEC'd left channel
  identically to the default 16 kHz firmware? If not, OpenWakeWord
  input path needs revisiting.
- Does the 48 kHz firmware change the analog 3.5 mm output level or
  the `xvf_host` parameter set? AEC tunes (`AUDIO_MGR_SYS_DELAY`,
  `AUDIO_MGR_REF_GAIN`) may need re-fitting.
- ALSA: confirm the device advertises 48 kHz as the *native* rate
  rather than just supporting it via plug. We want the kernel to do
  the resampling once, not per-stream.

## Why not just live with 16 kHz

Spotify is the only resident music source on the kitchen Pi (see
`project_kitchen_spotify_account`). Music is the use case where
fidelity matters; voice prompts and radio talk content tolerate
16 kHz. We'd be capping the only HiFi-relevant path in the system at
8 kHz of audio bandwidth.

## Depends on

- `wire-xvf3800-when-it-arrives/README.md` — base XVF3800 install
  must land first; 48 kHz flash is a follow-up so we have a known-good
  baseline to fall back to if the HA firmware misbehaves.
- Spotify librespot Connect receiver on the Pi (not yet wired).

## Suggested sequencing

1. Land the default 16 kHz firmware install (existing README).
2. Verify wake loop + canned acks + Piper + BBC radio all work end to
   end on the A10.
3. Then flash the HA 48 kHz firmware on a quiet evening, re-tune AEC
   if needed, and re-verify the wake loop hasn't regressed.

Rollback path: `dfu-util` back to the default 16 kHz blob.
