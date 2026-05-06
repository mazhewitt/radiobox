## Context

Slice 10 (Pi bringup) needs a working speaker and microphone to validate the end-to-end "Hey Radiobox, play Radio 4" loop on the Pi. The intended hardware — ReSpeaker XVF3800 plus a dedicated speaker — has not yet shipped. A ClearOne Chat 50 USB speakerphone is on hand: one USB cable, USB Audio Class compliant, omnidirectional voice mic with hardware echo cancellation, and a small voice-tuned mono speaker. It is functionally adequate for speech content (Radio 4, World Service, podcasts) and for shaking out the wake-word loop with real audio.

The constraint shaping this design: when the ReSpeaker finally arrives, the change must come out cleanly. Anything we add now must be removable as a single unit, with no edits to permanent capability specs that would have to be reverted.

## Approach

Treat the Chat 50 as a **labelled temporary deployment configuration**, not as a permanent capability extension. The existing capability surface already exposes the right seams:

- `wakeword-packaging` — `RADIOBOX_WAKE_CAPTURE_DEVICE` env var selects the ALSA capture device.
- `tts-packaging` — `RADIOBOX_TTS_AUDIO_OUT=alsa` plus the container's `/dev/snd` passthrough plays through whatever the ALSA default points at.
- `playback` (resolver/mpv) — same ALSA stack via `/dev/snd` passthrough into the resolver container.
- `audio-duck-on-wake` — pause-then-boop-then-capture flow is unchanged; the Chat 50's hardware AEC is opportunistic insurance, not a load-bearing assumption.

What's missing on a Pi with a Chat 50 plugged in is **provisioner knowledge**: how to find the Chat 50's ALSA card index (which can vary across boots), and how to route those env vars at it consistently. That's what `pi-temp-audio` adds — and only that.

## Detection mechanism

`lsusb` exposes the Chat 50 as ClearOne (vendor `0c63` / product `f001`, to be confirmed at install time on the actual unit). The provisioner script:

1. Runs `lsusb` and matches the vendor/product, OR (fallback) parses `aplay -l` / `arecord -l` for a card whose name contains "Chat" or "ClearOne".
2. Resolves the matched card to its ALSA index (e.g. `card 1`).
3. Writes `/etc/radiobox/pi-temp-audio.env` with the resolved identifier:

   ```sh
   RADIOBOX_PI_TEMP_AUDIO=chat50
   RADIOBOX_PI_TEMP_AUDIO_CARD_INDEX=1
   RADIOBOX_PI_TEMP_AUDIO_CAPTURE_DEVICE=plughw:1,0
   RADIOBOX_PI_TEMP_AUDIO_PLAYBACK_DEVICE=plughw:1,0
   RADIOBOX_PI_TEMP_AUDIO_DETECTED_AT=2026-05-06T10:00:00Z
   ```

4. Re-renders `/etc/radiobox/wakeword.env`, `/etc/radiobox/piper.env`, and `/etc/radiobox/resolver.env` with the matching values:

   - `RADIOBOX_WAKE_CAPTURE_DEVICE=${RADIOBOX_PI_TEMP_AUDIO_CAPTURE_DEVICE}`
   - `RADIOBOX_TTS_AUDIO_OUT=alsa` plus `RADIOBOX_TTS_AUDIO_DEVICE=${RADIOBOX_PI_TEMP_AUDIO_PLAYBACK_DEVICE}` (Piper wrapper passes `--device` to `aplay`).
   - Resolver/mpv `--audio-device=alsa/${RADIOBOX_PI_TEMP_AUDIO_PLAYBACK_DEVICE}` via the existing mpv args path.

   Re-rendering is an explicit *templating* step — there are no edits to existing static Quadlet sources. Existing env files on hosts where the flag is unset are unaffected.

`plughw:` (rather than bare `hw:`) is chosen so ALSA's plug layer handles sample-rate/format conversion when the Chat 50 doesn't natively match what mpv or `aplay` are emitting. The performance penalty is irrelevant for voice.

## Coexistence on a single `/dev/snd`

Three containers will share the Chat 50 simultaneously: wakeword (capture), Piper (playback), resolver/mpv (playback). ALSA `dmix`/`dsnoop` plug devices handle multi-client mixing, and `plughw:` resolves to a path that goes through them on a sensibly-configured Raspberry Pi OS install.

Risks and mitigations:

- **Mic capture during BBC playback** — solved already by `audio-duck-on-wake`: the wake event pauses mpv before opening the capture window. The Chat 50's hardware AEC means even pre-pause bleed should be tolerable for the ~50–500 ms between detection and pause acknowledgement, but the design does not depend on that.
- **Two simultaneous playback streams (Piper "Stopped" earcon + mpv mid-stream)** — possible during the brief race where Piper TTS overlaps a not-yet-paused mpv. Default `dmix` handles this; no special handling needed.
- **Boot-time card-index drift** — `lsusb`-based detection is run at provision time, not unit-start time. If the user replugs the Chat 50 across reboots, the provisioner re-runs and rewrites the env file. We do **not** add udev rules for persistent naming because that would be a permanent edit and the device is going away soon.

## Opt-in flag, not auto-detection

`RADIOBOX_PI_TEMP_AUDIO=chat50` must be set explicitly in the deploy invocation (e.g. via the Ansible inventory variable for the Pi host). This keeps the dev-VM (Lima vz, UTM) provisioning paths untouched and makes the temporary-ness visible in operator-facing config.

When the flag is empty/unset, the provisioner skips the entire branch and writes `wakeword.env`/`piper.env`/`resolver.env` with their pre-existing default values (capture device `default`, no explicit playback device). This is the path the dev VMs and the eventual ReSpeaker config use.

## Verifier scope

Probes added to `deploy/satellite/verify.sh`, all gated on `RADIOBOX_PI_TEMP_AUDIO=chat50`:

1. **Detection** — `/etc/radiobox/pi-temp-audio.env` exists and `RADIOBOX_PI_TEMP_AUDIO_CARD_INDEX` resolves to a card visible in `aplay -l`.
2. **Capture** — `arecord -D ${capture_device} -d 1 -f S16_LE -r 16000 -c 1 /tmp/probe.wav` exits 0 and the file is non-empty.
3. **Playback** — `aplay -D ${playback_device} /tmp/probe.wav` exits 0. (Audibility is operator-confirmed; the verifier prints "AUDIBLE CHECK REQUIRED" rather than failing.)
4. **Concurrent stack** — the existing fixture round-trip probe (wakeword fixture → orchestrator → resolver `/state=playing`) continues to pass with all three containers using the Chat 50.
5. **Live mic round-trip (manual)** — operator says the wake phrase + "play Radio 4" into the Chat 50; resolver `/state` reports `playing`. This is documented in the verifier output as a manual step, not auto-asserted.

On hosts where the flag is unset, every probe in this group reports `skip`, mirroring how the existing audio probes skip on Lima vz.

## Swap-out plan

When the ReSpeaker XVF3800 lands, the follow-up change does exactly three things:

1. Archive `openspec/specs/pi-temp-audio/` (the capability is removed, not edited).
2. Delete the Chat 50 detection branch from `deploy/satellite/provision-guest.sh` and the `pi-temp-audio.env.tmpl`.
3. Set `RADIOBOX_PI_TEMP_AUDIO=` (empty) on the Pi inventory and re-provision; the standard env files take over.

No code or test reverts are needed in the orchestrator, resolver, Piper, or wakeword. That's the point of scoping this as a separate capability.

## Out of scope

- **udev persistent-name rules** — would be a permanent edit; the Chat 50 is not staying.
- **Music-quality audio tuning** — Chat 50 speaker can't deliver it; that's a ReSpeaker-or-real-speaker concern.
- **AEC tuning / measurement** — Slice 9.5 / 10 own the AEC findings; this change just notes the Chat 50's built-in AEC is a happy bonus.
- **Far-field wake-detection improvement** — Chat 50 is omnidirectional close-talk; far-field is a ReSpeaker XVF3800 feature.
- **Per-station equalization or volume normalization** — out of scope for any audio device, not just this one.
