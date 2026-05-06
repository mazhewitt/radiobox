## 1. Provisioner detection branch (satellite)

- [ ] 1.1 Add a `RADIOBOX_PI_TEMP_AUDIO` inventory/env variable accepted by `deploy/satellite/provision-guest.sh`. When unset or empty the script's behaviour is unchanged. When set to `chat50`, the script enters the detection branch.
- [ ] 1.2 In the detection branch, run `lsusb` and match the ClearOne Chat 50 by USB vendor/product ID (`0c63:f001`, to be confirmed against the actual unit during install — record the observed value in the provisioner so a different revision can be added later).
- [ ] 1.3 Resolve the matched USB device to its ALSA card index by parsing `aplay -l` (fallback: parse `/proc/asound/cards` for a name containing `Chat` or `ClearOne`). If neither match succeeds, the provisioner exits non-zero with a clear "Chat 50 not enumerated; is it plugged into the Pi?" message.
- [ ] 1.4 Render `/etc/radiobox/pi-temp-audio.env` containing `RADIOBOX_PI_TEMP_AUDIO=chat50`, `RADIOBOX_PI_TEMP_AUDIO_CARD_INDEX`, `RADIOBOX_PI_TEMP_AUDIO_CAPTURE_DEVICE=plughw:<idx>,0`, `RADIOBOX_PI_TEMP_AUDIO_PLAYBACK_DEVICE=plughw:<idx>,0`, and a `RADIOBOX_PI_TEMP_AUDIO_DETECTED_AT` ISO-8601 timestamp.
- [ ] 1.5 Re-render `/etc/radiobox/wakeword.env` so `RADIOBOX_WAKE_CAPTURE_DEVICE` references the resolved capture device (instead of the default literal `default`).
- [ ] 1.6 Re-render `/etc/radiobox/piper.env` so `RADIOBOX_TTS_AUDIO_OUT=alsa` and add `RADIOBOX_TTS_AUDIO_DEVICE=${RADIOBOX_PI_TEMP_AUDIO_PLAYBACK_DEVICE}`. Confirm the Piper wrapper passes the device through to `aplay -D`; if it currently doesn't, add the minimal pass-through (no behaviour change when the var is unset).
- [ ] 1.7 Re-render `/etc/radiobox/resolver.env` so resolver/mpv launches with `--audio-device=alsa/${RADIOBOX_PI_TEMP_AUDIO_PLAYBACK_DEVICE}`. Confirm mpv accepts the format on the Pi at install time.
- [ ] 1.8 Add an explicit "stand-in temporary configuration" comment header to the rendered `pi-temp-audio.env`, including a one-line pointer to this change directory and the swap-out instructions (set the flag empty, re-run provisioning).

## 2. Provisioner skip path (satellite)

- [ ] 2.1 Verify that with `RADIOBOX_PI_TEMP_AUDIO` unset, `deploy/satellite/provision-guest.sh` produces byte-identical `wakeword.env`, `piper.env`, and `resolver.env` to the pre-change baseline on Lima vz, Lima qemu, and UTM. Capture before/after diffs in the slice notes.
- [ ] 2.2 Verify that the absence of `/etc/radiobox/pi-temp-audio.env` does not affect any existing systemd unit's `EnvironmentFile=` resolution. (The new file is referenced only via templating into the other env files, not as an additional `EnvironmentFile=` line on the Quadlets.)

## 3. Verifier coverage (satellite)

- [ ] 3.1 Add a probe `PT1` to `deploy/satellite/verify.sh` that asserts `/etc/radiobox/pi-temp-audio.env` exists and `RADIOBOX_PI_TEMP_AUDIO_CARD_INDEX` resolves to a card present in `aplay -l`. The probe reports `skip` when `RADIOBOX_PI_TEMP_AUDIO` is unset.
- [ ] 3.2 Add a probe `PT2` that runs `arecord -D ${RADIOBOX_PI_TEMP_AUDIO_CAPTURE_DEVICE} -d 1 -f S16_LE -r 16000 -c 1 /tmp/pt2.wav`, asserts exit 0, and asserts the file is non-empty. Reports `skip` when the flag is unset.
- [ ] 3.3 Add a probe `PT3` that runs `aplay -D ${RADIOBOX_PI_TEMP_AUDIO_PLAYBACK_DEVICE} /tmp/pt2.wav` and asserts exit 0. Print "AUDIBLE CHECK REQUIRED — confirm the Chat 50 made a sound" so the operator knows audibility is human-verified. Reports `skip` when the flag is unset.
- [ ] 3.4 Add a probe `PT4` that re-runs the existing fixture round-trip (`deploy/satellite/tests/wakeword-fixture-e2e.sh`) and asserts it still exits 0 with all three containers (wakeword, piper, resolver) consuming the Chat 50 concurrently.
- [ ] 3.5 Add a documented manual probe `PT5` (printed by the verifier, not auto-run) that walks the operator through saying the wake phrase + "play Radio 4" into the Chat 50 and watching `resolver /state` flip to `playing` within 10 s.

## 4. Documentation (satellite)

- [ ] 4.1 Update `deploy/satellite/README.md` with a new section "Pi temporary audio (Chat 50)" describing the opt-in flag, expected output of detection, and the swap-out procedure.
- [ ] 4.2 Add a one-paragraph entry to `TODO.md` Slice 10 noting that Chat 50 stand-in is in place and that the ReSpeaker XVF3800 swap is gated on hardware arrival, with a pointer to this change for the swap-out steps.
- [ ] 4.3 Run `openspec validate pi-temp-audio` (where available) clean before requesting review of this change.

## 5. End-to-end validation on Pi (satellite, manual)

- [ ] 5.1 Plug the Chat 50 into the Pi 5; run `deploy/satellite/setup.sh` with `RADIOBOX_PI_TEMP_AUDIO=chat50`.
- [ ] 5.2 Run `deploy/satellite/verify.sh`; confirm probes PT1–PT4 pass and PT5 prints its manual instructions.
- [ ] 5.3 Manually walk through PT5: speak the wake phrase + "play Radio 4" at the Chat 50 from ~30 cm away. Confirm the boop earcon is audible from the Chat 50 speaker, then BBC Radio 4 audio is audible from the Chat 50 speaker. Capture the latency from the spoken command to first audio (informational, not a gate).
- [ ] 5.4 Repeat 5.3 for "Hey Jarvis stop"; confirm playback stops and there is no spurious unpause.
- [ ] 5.5 Note any wake-self-trigger events observed during BBC Radio 4 playback (mic catching speaker bleed before the pause lands). Forward observations to the AEC notes for the eventual ReSpeaker arrival; do not treat as a regression for this change.

## 6. Future swap-out preparation (satellite, no work now)

- [ ] 6.1 Open a follow-up change stub `respeaker-xvf3800-bringup` (empty proposal) at the time the ReSpeaker ships from the supplier so that the Chat 50 archive happens in lockstep with the new hardware bringup. No work required in this change beyond noting the plan.
