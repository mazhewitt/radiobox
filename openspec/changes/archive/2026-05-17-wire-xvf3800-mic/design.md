# Design — wire-xvf3800-mic

## D1. Firmware variant: default 16 kHz USB plug-and-play

**Decision**: Ship the device on its as-shipped default firmware (USB Audio Class 2.0, 16 kHz / 32-bit / 2-channel processed output, left = AEC'd beamform, right = ASR-tuned auto-beam). No `dfu-util` flash in this change.

**Why**: The default firmware is the only one that's known-good for both the wake loop (16 kHz mono input matches OpenWakeWord) AND the Piper TTS path (22.05 kHz resamples cleanly down) AND the radio path (BBC live streams are 48 kHz AAC that ALSA already resamples). It's also the firmware Seeed ship validated and that all the wiki documentation maps to. Flashing a different variant on day one means debugging two problems simultaneously (new hardware AND new firmware).

**Alternatives considered**:
- **48 kHz HA variant** — would give Spotify near-native 44.1 → 48 kHz resample instead of the muddy 44.1 → 16 kHz, but Spotify isn't wired on the Pi yet, so we'd be optimising a path that doesn't exist. Deferred to [`02-48khz-output-for-spotify.md`](../../../.scratch/wire-xvf3800-when-it-arrives/02-48khz-output-for-spotify.md).
- **6-channel raw variant (4 mics + 2 ref)** — would let us move beamforming/AEC to the host. But the whole point of buying the XMOS variant over a bare 4-mic array is to NOT do that on the host CPU.

## D2. Output: XVF3800 3.5 mm jack → A10 MkII W AUX

**Decision**: Drive the A10 from the XVF3800's 3.5 mm headphone jack via a short shielded TRS-TRS cable. The A10 is treated as a dumb amplified speaker: WiFi/BT inputs disabled at the A10's UI (or simply never used).

**Why**: The XVF3800's on-chip AEC subtracts whatever it is *outputting* from whatever the mics hear. For AEC to work, every sound coming out of the speaker must have passed through the XVF3800's USB-Audio playback endpoint → 3.5 mm jack → A10 AUX → speaker. If audio reaches the A10 via WiFi (AirPlay, Spotify Connect direct to A10) or Bluetooth, the XVF3800 never saw it, has no reference for it, and AEC fails when that audio is playing.

**Alternatives considered**:
- **JST-PH 2.0 5W speaker connector on the XVF3800** — also AEC-correct, but the onboard amp is 5W and we already have a 52W speaker. Use the A10.
- **Drive A10 via WiFi from the Pi** (e.g. shairport-sync to A10) — kills AEC on every WiFi-played stream. Hard no.
- **Drive A10 via Spotify Connect directly** — same problem. Hard no.

**Consequence**: The A10's WiFi/multi-room features are intentionally unused. If we ever want multi-room Audio Pro, that's a separate architectural decision involving a different AEC strategy (probably "no AEC during multi-room, ignore wakes during playback").

## D3. AEC tuning baseline: bake at provision time, persist on device

**Decision**: A one-shot Ansible task runs `xvf_host` over USB once (during initial deploy and re-runnable) to set the AEC tuning baseline and persist it on the device via `xvf_host save_configuration 1`. The values are pinned in the role's defaults.yml (or host_vars) so they're version-controlled.

Baseline values to start from (Seeed defaults, may be tuned post-validation):
- `AUDIO_MGR_MIC_GAIN`: 90 (default)
- `AUDIO_MGR_REF_GAIN`: 8.0 (default — re-tune if reference signal level doesn't match playback level hitting the speaker)
- `AUDIO_MGR_SYS_DELAY`: 12 (default — likely needs bumping to compensate for the mpv buffer + ALSA latency between USB out and A10 emitting; expect 50-200 ms of host-side delay = tens of `SYS_DELAY` units)
- `PP_AGCGAIN`: 2.0 (default)
- `PP_DTSENSITIVE`: default; bump if music bleeds through during wake, lower if user voice gets clipped

Output volume on the XVF3800 host-side ALSA mixer pinned around 75% so the A10's own volume knob is the user-facing control (avoids clipping the line-level output).

**Why persist on-device**: The XVF3800 retains settings across USB unplug/replug if `save_configuration` was called. Without it, every reboot resets to factory defaults and we'd need to re-tune from container startup — fragile and racy.

**Why not in `asound.conf`**: `asound.conf` is host-side ALSA config; AEC tuning lives on the XMOS DSP and isn't reachable from ALSA. The `xvf_host` CLI is the only path to those parameters.

## D4. Keep C50 aliases for one release as rollback

**Decision**: Don't delete the `plug_C50*` block from `satellite/etc/asound.conf` in this change. Add `plug_XVF3800*` alongside. Retire the C50 block in a follow-up cleanup change once XVF3800 has run cleanly for 2+ weeks.

**Why**: The cutover is a single physical action; if the XVF3800 misbehaves (firmware quirk, cable issue, AEC tuning takes longer than expected), we want "revert host_vars commit + unplug XVF3800 + plug C50 back in + redeploy" to fully restore the previous state with no container rebuild. Leaving the aliases costs ~40 lines of `asound.conf` for two weeks.

**Trade-off**: Two device blocks in the same `asound.conf` may confuse a reader who doesn't know the cutover is in progress. Mitigated by a header comment marking C50 as the rollback path and naming the cleanup change.

## D5. dmix retention on capture? No.

**Decision**: Mirror the existing C50 asymmetric topology — `dmix_XVF3800` for playback (multi-writer mixing), direct `hw_XVF3800` for capture (single consumer).

**Why**: Although on-chip AEC removes one reason for software-side capture mixing, the architectural reason for `dmix` on playback is unchanged: multiple containers (resolver mpv, Piper TTS, canned-ack, voice-timers chime) write concurrently to the single USB-Audio playback endpoint, and dmix is what lets them share it without one kicking the others off. That logic doesn't change with the new mic. Capture remains single-consumer (wake loop only) so it stays direct.

## D6. Cabling and physical concerns

- **Short shielded TRS-TRS cable** (≤1 m). Long unshielded cables next to USB or mains will pick up noise that AEC can't subtract (it'd need an analog reference loopback, which the XVF3800 doesn't provide).
- **A10 auto-standby**: Audio Pro AUX-input speakers often sleep when no signal is detected, then take 1-2 s to wake. That would chop the head off canned acks. Check the A10's user-accessible config for "AUX always-on" / "direct mode" — if not exposed, mitigation is to play a low-level pilot tone (or rely on the canned-ack itself being long enough that the leading clip is minor).
- **Mount geometry**: The XMOS AEC tunes for a fixed mic-to-speaker geometry. Once installed, don't move either independently — re-tuning `AUDIO_MGR_SYS_DELAY` is required if the path length changes meaningfully.

## D7. What we are NOT doing

- Not flashing a different firmware. (See D1.)
- Not removing C50 aliases. (See D4.)
- Not enabling the LED ring or DoA visualisation, even though `xvf_host` makes it easy. Separate change to keep this one purely an audio-path swap.
- Not changing the OpenWakeWord confidence threshold pre-emptively. If far-field acceptance shows the threshold is wrong for the new SNR profile, raise a follow-up after measurement.
- Not changing any orchestrator code. The wake-word-loop spec already accommodates hardware AEC; this change is the hardware that makes the existing requirement true.
