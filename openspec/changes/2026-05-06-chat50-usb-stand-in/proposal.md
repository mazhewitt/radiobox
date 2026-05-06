## Why

Slice 10 brings the deployment up on real Pi hardware, but the proper voice I/O — a ReSpeaker XVF3800 mic array plus a dedicated speaker — has not yet arrived. A ClearOne Chat 50 USB speakerphone is on hand: a single USB Audio Class device that exposes both an omnidirectional voice-tuned microphone (with hardware echo cancellation) and a small mono speaker. It is good enough to run the full wake → understand → resolve → play loop end-to-end on the Pi for speech content, which closes Slice 10's "done when" while ReSpeaker delivery is in transit.

The point of this change is to land the Chat 50 as an explicit, labelled temporary configuration — not as a permanent code path. When the ReSpeaker arrives, the stand-in is removed by archiving this capability and replacing the env file. Nothing in the orchestrator, resolver, wakeword loop, ducking flow, or container packaging needs to change either way: the existing `RADIOBOX_WAKE_CAPTURE_DEVICE`, `RADIOBOX_AUDIO_OUT`, and `RADIOBOX_TTS_AUDIO_OUT` env vars are already the seam.

This is a Slice 10 (Pi bringup) sub-deliverable. It involves no content-tier work; it's a `satellite`-target change touching provisioning and the verifier only.

## What Changes

- Add a Pi-only provisioner step that detects a Chat 50 (or compatible USB Audio Class device) by USB vendor/product or `aplay -l` card name, picks the correct ALSA `hw:` / `plughw:` identifier, and writes a `/etc/radiobox/pi-temp-audio.env` file referenced from the existing `wakeword.env`, `piper.env`, and `resolver.env` env files.
- Bake the device-detection logic into `deploy/satellite/provision-guest.sh` behind a `RADIOBOX_PI_TEMP_AUDIO=chat50` opt-in so the existing dev-VM and ReSpeaker paths are unaffected. When the flag is unset, provisioning behaves exactly as before.
- Add verifier probes (skipped on hosts where the flag is not set) that confirm: the Chat 50 is enumerated, capture works (`arecord` round-trip), playback works (`aplay` of a known WAV is audible per operator confirmation or measurable peak), and the wake → boop → capture → play loop completes without ALSA contention between the wakeword, Piper, and resolver/mpv containers all sharing the single device.
- Document the swap procedure: when the ReSpeaker arrives, set `RADIOBOX_PI_TEMP_AUDIO=` (empty) and re-run provisioning; the env file is removed and the standard ReSpeaker / dedicated-speaker config takes over.
- Record known limitations as part of the capability spec: speaker is voice-tuned (BBC speech content fine, music thin and mono); mic is omnidirectional with no far-field beamforming, so wake-detection range and noise rejection are weaker than the eventual ReSpeaker.

## Capabilities

### New Capabilities

- `pi-temp-audio`: Pi-only, opt-in, time-boxed mic+speaker stand-in via a single USB Audio Class device (ClearOne Chat 50 as the canonical instance). Owns device detection, env-file generation, verifier coverage, and the documented swap-out procedure. Designed to be archived as a unit when the ReSpeaker XVF3800 arrives — no permanent edits to other capabilities.

### Modified Capabilities

- None. The existing `wakeword-packaging`, `tts-packaging`, `playback`, and `audio-duck-on-wake` requirements are unchanged: they already speak in terms of `/dev/snd` passthrough and configurable ALSA device names, and the Chat 50 simply binds those knobs to a specific card on the Pi.

## Impact

- **Code:** No application-code changes. Orchestrator, resolver, Piper, and wakeword binaries/containers are untouched.
- **Deploy:** `deploy/satellite/provision-guest.sh` gains a Chat 50 detection branch gated on `RADIOBOX_PI_TEMP_AUDIO=chat50`. New env-file template `deploy/satellite/templates/pi-temp-audio.env.tmpl`. Existing `wakeword.env`, `piper.env`, and `resolver.env` templates reference the new file via `EnvironmentFile=` ordering or shell-source so the ALSA card identifier flows through to the wakeword, Piper, and resolver/mpv containers without touching their Quadlet sources.
- **Dependencies:** None. ALSA + `usbutils` (`lsusb`) are already on the Pi base image. No new container images.
- **Runtime:** Single shared `/dev/snd` audio stack. Wakeword captures while Piper synthesises confirmations and mpv plays content; the Chat 50's hardware AEC is expected to reduce wake-self-trigger from BBC speech leaking into the mic, but is **not** depended on by the design — the existing pause/earcon ducking flow remains the canonical mitigation.
- **Tests:** New verifier probes (gated on `RADIOBOX_PI_TEMP_AUDIO=chat50`) exercise capture, playback, and the full live-mic round-trip. CI on Lima vz is unaffected — the flag is unset and the probes skip cleanly. UTM Slice 9.5 is unaffected for the same reason.
- **Lifetime:** This change is explicitly time-boxed. When the ReSpeaker XVF3800 lands, the follow-up change archives `pi-temp-audio` as a single unit (the env file, the detection branch, the verifier probes, and this spec) and the Pi continues running on the standard config. No migration shims required.
