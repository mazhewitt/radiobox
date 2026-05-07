## Why

The previous `pi-podman-deployment` change shipped the full Podman/Quadlet stack to the Pi 5, but two functional gaps remain: (1) the wakeword and piper containers can't actually use `/dev/snd` — PortAudio inside the wakeword container rejects `plughw:CARD=C50,DEV=0` (only `hw:2,0` is enumerated), and piper's ALSA output crashes at `pcm_dmix.c: unable to open slave` because there's no `/etc/asound.conf` in the image; and (2) several verification scenarios from that change were marked `[~]` deferred because they depended on working in-container audio, on a clean idempotency rerun, or on a reboot test that wasn't performed during the deploy window.

This change closes both gaps so the Pi satellite is a fully verified deployment target — not just a passing PLAY RECAP.

## What Changes

- Make the wakeword container open the USB capture device successfully — switch `wake_capture_device` to a `hw:` form (or render an in-container `/etc/asound.conf` that maps a stable name) so PortAudio enumeration matches what the orchestrator hands openwakeword.
- Make the piper container play TTS audio out the same USB device — render an `/etc/asound.conf` (or set `ALSA_PCM_*`/`AUDIODEV`) inside the piper image so dmix/default fall back to a `hw:` PCM that exists in the container.
- Fix the pre-existing `gluetun_netns: Tag Gluetun image as local` task that forces `changed=1` on every run (it uses `changed_when: true` unconditionally — should compare existing tag instead). This unblocks the idempotency scenario from the prior change and also stops the noise on UTM.
- Run and record the deferred verification scenarios from `pi-deployment`: arecord device visibility, audio GID in `podman inspect`, full wake→intent→audio output e2e on the Pi, idempotent rerun (`changed=0`), and post-reboot health.

## Capabilities

### New Capabilities

(none)

### Modified Capabilities

- `pi-deployment`: tighten the USB-audio-passthrough requirement so the wakeword container can actually open the capture device and piper can actually drive playback — current scenarios stop at "the device node is mounted and the audio GID is present", which leaves the failure mode shipped. Also tighten the idempotency scenario so it's verifiable on a clean rerun.
- `wakeword-packaging`: add a requirement that the image ships ALSA configuration sufficient for openwakeword/PortAudio to open the operator-supplied capture device without translation surgery.
- `tts-packaging`: add a requirement that the piper image ships ALSA configuration sufficient to play to the operator-supplied output device without dmix slave failures.

## Impact

- **Ansible roles**: `gluetun_netns` (idempotency fix); possibly `image_delivery` or new role logic to render `/etc/asound.conf` into wakeword/piper containers (or a Quadlet `Volume=` mount of a host-rendered config).
- **Container images**: wakeword and piper images may need a default `/etc/asound.conf` baked in (preferred — keeps Quadlets clean) or a templated config mount (fallback — keeps images unchanged).
- **Inventory**: `wake_capture_device` may change from `plughw:CARD=C50,DEV=0` to a `hw:` form on the Pi host_vars; piper may gain an analogous output-device var.
- **Verification scripts**: `deploy/satellite/health-check.sh` (or a new Pi-specific verify script) extended to cover the deferred scenarios end-to-end.
- **No deployment-target expansion**: Pi remains the only new target — UTM gets the gluetun idempotency fix as a side benefit but no behavior change.
- **Out of scope**: ReSpeaker XVF3800 hardware migration (separate change when the device arrives — Chat 50 is the current capture device).
