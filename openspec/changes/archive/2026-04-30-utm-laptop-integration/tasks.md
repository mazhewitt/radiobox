## 1. Pre-flight smoke against UTM (laptop)

- [ ] 1.1 [laptop] SSH into `192.168.64.5` as the guest login user; confirm `arecord -l` and `aplay -l` both list the UTM Sound device's HDA codec. If either is empty, fix UTM Sound settings or macOS TCC mic permission per `deploy/utm/VM-REQUIREMENTS.md` before continuing.
- [ ] 1.2 [vm] Verify the guest login user is in the `audio` group (`groups`); if not, `sudo usermod -aG audio "$USER"` and re-login. Without this, non-root `arecord`/`aplay` fail with "cannot find card '0'" even though the kernel sees the device.
- [ ] 1.3 [vm] As the guest user, capture five seconds of mic audio (`arecord -d 5 -f cd /tmp/mic-test.wav`) and play it back (`aplay /tmp/mic-test.wav`). Round-trip should be audible from the laptop speakers. Resolve any silence or distortion before deploying.

## 2. First deploy of the satellite stack onto UTM (laptop)

- [ ] 2.1 [laptop] Run `VM_PROVIDER=ssh VM_HOST=192.168.64.5 VM_USER=<guest-login> deploy/satellite/setup.sh`. Expect all six Quadlets to install and start: Gluetun, Chromium, resolver, orchestrator, Piper, wakeword.
- [ ] 2.2 [vm] On the guest, inspect `/etc/containers/systemd/radiobox-wakeword.container` and confirm it includes `AddDevice=/dev/snd` and `GroupAdd=audio` (slice-9 conditional path). If the provisioner emitted the no-audio variant despite UTM exposing `/dev/snd`, fix the detection logic in `deploy/satellite/provision-guest.sh` inside this slice — do not patch the Quadlet by hand.
- [ ] 2.3 [vm] Repeat task 2.2 for `radiobox-resolver.container` and `radiobox-piper.container` — both should also have the audio passthrough variant on UTM.
- [ ] 2.4 [vm] `systemctl is-active` returns `active` for all six units. `journalctl -u radiobox-gluetun -n 50` shows VPN Connected and kill-switch on.
- [ ] 2.5 [laptop] `curl http://192.168.64.5:8080/health` reports orchestrator + resolver healthy.

## 3. Verifier run on UTM (laptop)

- [ ] 3.1 [laptop] Run `deploy/satellite/verify.sh` against the UTM guest. Expect ZW1, ZW2, ZW3, ZW4 all to pass — note that ZW3 (capture device visibility) must NOT skip on UTM, unlike Lima vz.
- [ ] 3.2 [vm] If ZW3 fails because the container cannot open `/dev/snd`, check the wakeword container user's `audio` group membership — this is the typical failure mode (mirrors the slice-7 LocalMpv finding).

## 4. Regression check: existing CLI and fixture paths still work (laptop)

- [ ] 4.1 [laptop] Run `radiobox listen sounds/wake-play-radio4.wav` against the UTM orchestrator endpoint. Expect a successful tool envelope and resolver `/state` reporting `playing` for `bbc_radio_fourfm`. This validates the orchestrator + resolver path independently of the live mic loop.
- [ ] 4.2 [laptop] Run `deploy/satellite/tests/wakeword-fixture-e2e.sh` (the slice-9 fixture round-trip) against the UTM guest. Expect exit 0. If it passes here and on Lima vz, the architecture is intact across both drivers.

## 5. Switch wakeword to live ALSA (vm)

- [ ] 5.1 [vm] Edit `/etc/radiobox/wakeword.env`: set `RADIOBOX_WAKE_ENABLED=true`, `RADIOBOX_WAKE_INPUT=alsa`, `RADIOBOX_WAKE_CAPTURE_DEVICE=hw:0,0` (match `arecord -l` from task 1.1), leave `RADIOBOX_WAKE_CONFIDENCE` at the slice-9 value for now (we will tighten in task 7).
- [ ] 5.2 [vm] `sudo systemctl restart radiobox-wakeword.service`; tail `journalctl -u radiobox-wakeword -f`. Expect the continuous detect loop to start and report it has opened the capture device.
- [ ] 5.3 [vm] Speak the wake phrase into the laptop mic; expect a wakeword detection log line. If no detection fires on real voice but fixture mode works, suspect macOS TCC mic permission first (silent-denial failure mode) — re-grant in System Settings → Privacy & Security → Microphone.

## 6. Live end-to-end: "Hey Radiobox, play Radio 4" (laptop + vm)

- [ ] 6.1 [laptop] In a quiet-ish room, speak "Hey Radiobox, play Radio 4" into the laptop mic. Verify in this order:
  - `journalctl -u radiobox-wakeword` shows a detection above threshold,
  - `journalctl -u radiobox-orchestrator` shows a `/listen` span with `source=wakeword`,
  - Piper "playing Radio 4" (or equivalent) is audible from the laptop speakers,
  - Radio 4 audio is audible from the laptop speakers,
  - `curl http://192.168.64.5:3000/state` (or via orchestrator MCP) reports `playing` for `bbc_radio_fourfm`.
- [ ] 6.2 [laptop] Repeat 6.1 three times to confirm reliability is not a one-off success. If any of the five gates fail intermittently, capture the failing condition (no wake / wake but no Piper / Piper but no Radio 4 / etc.) for the slice notes.

## 7. Real-voice fixture replacement and verifier threshold tightening

- [ ] 7.1 [vm] On the UTM guest, capture a real-voice "Hey Radiobox, play Radio 4" fixture using `arecord` at the format expected by OpenWakeWord (mono, model sample rate, ~5 s). Save to `/tmp/wake-play-radio4-real.wav`.
- [ ] 7.2 [vm] Validate the fixture by running the wakeword service in fixture mode against it (`RADIOBOX_WAKE_INPUT=fixture`, `RADIOBOX_WAKE_FIXTURE_PATH=/tmp/wake-play-radio4-real.wav`). Record the OpenWakeWord confidence score it produces.
- [ ] 7.3 [laptop] Copy the fixture down and commit it as `sounds/wake-play-radio4.wav` (overwriting the synthesized version). Document the recording context (speaker, distance, mic gain, observed confidence) in the slice's archive notes.
- [x] 7.4 [laptop] Tighten the verifier ZW4 confidence threshold from the slice-9 `0.05` accommodation to a production-realistic floor (target: at least `0.5`, set as `observed_confidence - 0.1` margin). Update `deploy/satellite/verify.sh` (or the env file template, wherever the threshold lives) and add the change to the spec scenario in `wakeword-packaging`.
- [ ] 7.5 [laptop] Re-run `deploy/satellite/tests/wakeword-fixture-e2e.sh` on UTM and on Lima vz to confirm both still pass with the tightened threshold against the new real-voice fixture.

## 8. Latency measurement (laptop)

- [ ] 8.1 [laptop] Instrument or wall-clock the path from end-of-spoken-phrase to first audible Radio 4 audio. Three measurements is enough — record min/median/max alongside slice 8's ~2.9 s Piper-only number in the slice's archive notes and in `TODO.md` under "Slice 9.5 delivered".

## 9. Wake-reliability observations (laptop)

- [ ] 9.1 [laptop] With Radio 4 actively playing, listen for cases where the laptop mic re-triggers wakeword on speaker output. Record (a) approximate frequency (per minute / per hour), (b) which sounds trigger it (Piper confirmations, BBC speech, BBC music), (c) any quick mitigations that obviously help (e.g. lowering speaker volume).
- [ ] 9.2 [laptop] Capture findings as part of the slice's archive notes; explicitly state whether they justify the slice-10 ReSpeaker XVF3800 hardware AEC commitment or whether software ducking would suffice. This is the empirical input for OQ-AEC.

## 10. Resolve open questions from the archived wake-word-mic-loop design

- [ ] 10.1 [laptop] OQ1 (default wake-word model): record the model used during slice 9.5 validation and its observed false-positive / false-negative behaviour in this room. Decide whether to keep the slice-9 default or pin a different one as the `RADIOBOX_WAKE_MODEL` shipped value. Capture in archive notes.
- [ ] 10.2 [vm] OQ3 (does wakeword need `/health`): if the slice surfaced silent-failure modes that systemd's liveness wouldn't catch (e.g. capture loop stuck without exiting), open a small follow-up task to add a `/health` endpoint. If not, record the decision to skip it.

## 11. Operator runbook (laptop)

- [x] 11.1 [laptop] Write `deploy/utm/README.md` as the operator runbook: prerequisites (point at `VM-REQUIREMENTS.md`), deploy command, fixture-vs-live wakeword switch, how to run the live validation. Keep it short — `VM-REQUIREMENTS.md` is the heavy doc.

## 12. Archive

- [ ] 12.1 [laptop] Update `TODO.md` slice-9.5 section: mark complete, add delivered notes (latency number, wake reliability observations, OQ1/OQ3 resolutions, real-voice fixture commit hash).
- [x] 12.2 [laptop] `openspec validate utm-laptop-integration` clean.
- [ ] 12.3 [laptop] Archive the change to `openspec/changes/archive/2026-MM-DD-utm-laptop-integration/` and sync the modified `wakeword-packaging` and `wake-word-loop` deltas into `openspec/specs/`.
