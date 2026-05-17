## 1. Pre-arrival prep (laptop, no hardware needed)

- [x] 1.1 Draft `plug_XVF3800` alias block in [`satellite/etc/asound.conf`](../../../satellite/etc/asound.conf) mirroring the existing `plug_C50` family: `hw_XVF3800` (direct hw, `card "Array"` — verify the friendly name on the wiki / via someone else's `arecord -L` output), `dmix_XVF3800` (ipc_key distinct from C50, slave params S16_LE/16000/2/period_size 1024), `plug_XVF3800_play`, `plug_XVF3800_cap`, asymmetric `plug_XVF3800`, and `plug_XVF3800_chime`. Header-comment the C50 block as the rollback path.
- [x] 1.2 Draft the `host_vars/radiobox-pi.yml` switch as a separate commit on the change branch: six knobs flipped, `wake_hardware_aec` unchanged at `"true"`. Don't merge yet.
- [ ] 1.3 Capture baseline metrics from the current C50 setup so we can compare post-cutover: 5 minutes of wake-loop log (detection count, false-positive count, average wake confidence), one "hey jarvis stop" while Radio 4 plays at full volume (save the dispatched WAV + its ASR transcript — this is the bleed baseline). **[OPERATOR — needs Pi access while C50 still attached.]**
- [ ] 1.4 Confirm A10 MkII W's AUX auto-standby behaviour from its manual. If it has an "always-on" / "direct" toggle, set it. If not, note the wake-from-standby latency and decide whether a pilot-tone mitigation is needed. **[OPERATOR — needs the speaker manual / unit.]**
- [ ] 1.5 Source a short (≤1 m) shielded TRS-TRS cable. Test-fit the XVF3800 case position relative to the A10 so the cable run stays away from USB and mains. **[OPERATOR — physical.]**

## 2. Provisioning (Ansible, no hardware needed)

- [x] 2.1 Add a new Ansible role [`deploy/ansible/roles/xvf3800_init/`](../../../deploy/ansible/roles/xvf3800_init/) that runs `xvf_host save_configuration 1` after setting the AEC tuning baseline (D3 values). Wired into [`deploy/ansible/update.yml`](../../../deploy/ansible/update.yml) after `service_lifecycle`. **Partial idempotency**: device-side set-commands are no-ops when values match, but the role currently always writes + flashes on each play. Read-modify-only-if-changed deferred until `xvf_host`'s read-output format is pinned on first hardware install (TODO documented in the role README).
- [x] 2.2 Pin the AEC baseline values in [`roles/xvf3800_init/defaults/main.yml`](../../../deploy/ansible/roles/xvf3800_init/defaults/main.yml) so they're version-controlled, not in-Ansible-task literals. Comment references change `wire-xvf3800-mic` design.md D3.
- [x] 2.3 The role gracefully skips when the XVF3800 is not detected (lsusb against VID:PID 2886:001a, no device → debug-message-and-skip), so the same role works on UTM, mac_studios, the legacy C50-era Pi, and the post-cutover Pi without conditional inclusion in `update.yml`.

## 3. Physical install (Pi, hardware needed)

- [ ] 3.1 Unplug the C50 from the Pi. Leave it accessible — it's the rollback.
- [ ] 3.2 Plug the XVF3800 into the Pi via its USB-C port (near the 3.5 mm jack, XMOS side).
- [ ] 3.3 Verify the Pi enumerates it: `ssh radiobox-pi 'arecord -l && arecord -L | grep -i array'`. Confirm the ALSA card name matches whatever the `hw_XVF3800` alias resolves to. If different, fix the alias before continuing.
- [ ] 3.4 Plug the TRS-TRS cable from the XVF3800's 3.5 mm jack into the A10's AUX input. Confirm the A10 is set to AUX mode (not WiFi/BT).

## 4. Cutover (Pi)

- [ ] 4.1 Merge / `make deploy-pi` with both the `asound.conf` change (Task 1.1) and the `host_vars` switch (Task 1.2). Verify the new asound.conf lands inside the satellite container, then restart the satellite + wakeword services so they re-open ALSA against `plug_XVF3800`.
- [ ] 4.2 Re-run the Ansible `xvf_host` task (Task 2.1) against the now-present device to apply + persist the AEC baseline.
- [ ] 4.3 Sanity-check: `ssh radiobox-pi 'podman exec radiobox-wakeword arecord -D plug_XVF3800 -d 2 -f S16_LE -r 16000 /tmp/test.wav && podman exec radiobox-wakeword aplay -D plug_XVF3800 /tmp/test.wav'` (the canonical local-loop test). If silent, debug the alias / device-enumeration mismatch before going further.

## 5. Validation

- [ ] 5.1 **Wake loop fires.** Say "hey jarvis play radio 4" from arm's length. Wake detects, capture dispatches, Radio 4 plays through the A10. Check the dispatched WAV transcribes cleanly.
- [ ] 5.2 **Far-field claim.** Repeat from ~3-4 m. Wake should still fire reliably (C50 baseline was ~1-2 m). If not, raise a scratch follow-up — don't pre-tune the confidence threshold.
- [ ] 5.3 **All four playback sinks emit through the A10**, none falling back to HDMI: canned ack ("right you are"), Piper TTS (any spoken confirmation), resolver mpv (any radio station), voice-timers chime (set a 5-second timer and wait for it).
- [ ] 5.4 **The closing test for `.scratch/preroll-radio-bleed-needs-aec/`.** Play Radio 4 at full volume on the A10. Say "hey jarvis stop". Pull the dispatched WAV from the activations volume (per the README in the scratch issue). Transcribe locally. Acceptance: the transcript contains "hey jarvis stop" (or a recognisable variant) with NO radio content merged in. If clean: close the scratch issue with the transcript pasted. If not clean: tune `AUDIO_MGR_SYS_DELAY` upward (host playback latency compensation) and re-measure.
- [ ] 5.5 **Re-run unified-barge-in Group 8.2-8.6** on the XVF3800 with playback active. Nothing should regress vs the C50 run.
- [ ] 5.6 **Noise tolerance.** With background TV/music from a separate source (laptop speakers, not the A10), verify wake still fires reliably. This is the DNN-noise-suppression claim under test.

## 6. Acceptance and follow-ups

- [ ] 6.1 Close [`.scratch/preroll-radio-bleed-needs-aec/`](../../../.scratch/preroll-radio-bleed-needs-aec/) with the validation transcript from Task 5.4.
- [ ] 6.2 Update memory note `project_hardware_respeaker_xvf3800` from "ordered, unblocks Slice 9" to a deployed-state summary (card name, baseline AEC tunings, A10 routing).
- [ ] 6.3 Update or close [`.scratch/wire-xvf3800-when-it-arrives/README.md`](../../../.scratch/wire-xvf3800-when-it-arrives/README.md). The `02-48khz-output-for-spotify.md` follow-up stays open and gets re-triaged when librespot lands.
- [ ] 6.4 Raise a follow-up change (or scratch) for the C50 cleanup (delete aliases from `asound.conf`, remove C50-specific Ansible tasks, decommission the device). Schedule it for ~2 weeks after this change merges.
- [ ] 6.5 If far-field acceptance (5.2) or noise tolerance (5.6) shows the OpenWakeWord threshold is now too lax or too strict for the new SNR profile, raise a scratch follow-up; do not adjust pre-emptively.
