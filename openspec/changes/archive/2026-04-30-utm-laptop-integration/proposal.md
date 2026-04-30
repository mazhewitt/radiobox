## Why

Slice 9 landed the wake-word service architecture but validated only the fixture-mode round-trip on Lima vz (no audio HW). The end-to-end claim — "Hey Radiobox, play Radio 4" producing audible Radio 4 — is therefore unproven. Pi hardware is the next deploy target, and bringing it up against an unproven live-audio loop conflates two risk sources (Pi I/O quirks vs. our own audio plumbing). UTM is the only laptop-native VM platform that exposes bidirectional CoreAudio passthrough, so it is the right place to retire the audio-stack risk before slice 10.

This is Phase C / Slice 9.5 from `TODO.md`. The UTM VM is already provisioned at `192.168.64.3` (Debian 13 trixie, arm64); `deploy/utm/VM-REQUIREMENTS.md` is the standing runbook for the VM itself. Tiers involved: T1/T2/T3 (the resolver runs unchanged inside the bbc netns, behind Gluetun→NordVPN UK). Deployment target: `vm` (UTM laptop guest).

## What Changes

- Run `deploy/satellite/setup.sh` against the UTM guest via `VM_PROVIDER=ssh`; install the same six Quadlets (Gluetun, Chromium, resolver, orchestrator, Piper, wakeword) that ship to Lima vz. The provisioner's slice-9 conditional `/dev/snd` path must emit `AddDevice=/dev/snd` + `GroupAdd=audio` automatically since UTM exposes a real ALSA card.
- Switch `radiobox-wakeword.service` from fixture to live ALSA: `RADIOBOX_WAKE_INPUT=alsa`, `RADIOBOX_WAKE_CAPTURE_DEVICE=hw:0,0`, guest login user added to the `audio` group, macOS TCC mic permission granted to UTM.
- Live integration validation: speaking "Hey Radiobox, play Radio 4" into the laptop mic produces a wakeword detection log line, a `source=wakeword` `/listen` orchestrator span, audible Piper confirmation through the laptop speakers, audible Radio 4, and resolver `/state` reporting `playing` for `bbc_radio_fourfm`. `radiobox listen sounds/wake-play-radio4.wav` continues to work as a regression check.
- Capture a real-voice fixture from the UTM guest's mic and replace the synthesized `sounds/wake-play-radio4.wav`. Tighten verifier ZW4's confidence threshold back from the 0.05 used for synthesized speech toward a production value.
- Measure end-to-end wake-to-audio latency and record it alongside slice 8's Piper note (~2.9 s for a short phrase).
- Capture wake-reliability observations during BBC playback (laptop mic re-triggering on speaker output) — empirical input that justifies the ReSpeaker XVF3800 AEC mic upgrade in slice 10.
- Decide OQ1 (default wake-word model) and OQ3 (whether wakeword needs `/health`) from the now-archived `wake-word-mic-loop` design empirically.
- Add a brief operator runbook at `deploy/utm/README.md` (the heavy doc stays at `deploy/utm/VM-REQUIREMENTS.md`).

Out of scope (explicit hand-off to slice 10): Pi I2S, GPIO, audio HAT overlays, ReSpeaker XVF3800 integration. Lima vz remains the CI driver after this slice; UTM is the laptop integration / hands-on dev driver.

## Capabilities

### New Capabilities

<!-- None — slice 9.5 is a validation/integration slice on top of capabilities already shipped in slices 6–9. -->

### Modified Capabilities

- `wakeword-packaging`: live-ALSA configuration (`RADIOBOX_WAKE_INPUT=alsa`, capture device, `audio` group membership, `/dev/snd` passthrough) is promoted from "scaffolded but unvalidated" to a first-class supported deployment mode, with verifier coverage that asserts a real capture card is present on hosts that should have one.
- `wake-word-loop`: the fixture WAV is canonically a real-voice recording, not synthesized speech; the confidence threshold contract is tightened accordingly so fixture-mode probes exercise a production-realistic detection threshold.

## Impact

- **Code:** No expected changes to `crates/` or `resolver/`. The slice is `deploy/`-shaped: `deploy/utm/README.md` (new operator runbook), `deploy/satellite/verify.sh` (probe ZW3 / ZW4 tightening), and `sounds/wake-play-radio4.wav` (replaced with a real-voice capture). `satellite/` Python may take small config-handling tweaks if the live-ALSA path surfaces any rough edges, but no architectural changes.
- **Deploy:** Reuses `deploy/satellite/setup.sh` with `VM_PROVIDER=ssh VM_HOST=192.168.64.3` against the UTM guest. No UTM-specific deploy script — the host already detects `/dev/snd` and conditions Quadlets accordingly. Adds an operator runbook covering UTM Sound device toggle, TCC mic permission, and `audio` group membership.
- **Dependencies:** None new. UTM ≥ 4.5 and a Debian 13 arm64 base image are operator prerequisites, documented in the existing `deploy/utm/VM-REQUIREMENTS.md`.
- **Runtime:** Wakeword runs in root netns with live ALSA capture; resolver/Chromium remain in the bbc netns behind Gluetun→NordVPN UK; orchestrator and Piper remain in root netns. No netns or VPN topology changes.
- **Tests:** Verifier probe ZW3 (capture device visibility) is now expected to pass on UTM (it correctly skips on Lima vz). Probe ZW4 confidence threshold tightens once the real-voice fixture lands. No new CI coverage — UTM is not added to CI in this slice; CI keeps running on Lima vz.
- **Outputs feeding slice 10:** measured wake-to-audio latency, wake-reliability observations during playback, OQ1 (default model) and OQ3 (`/health` decision) resolutions. These are recorded in `TODO.md` and the slice's archive notes, not as new spec requirements.
