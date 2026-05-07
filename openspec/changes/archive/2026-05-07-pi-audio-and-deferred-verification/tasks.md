## 1. Reconnaissance

- [x] 1.1 Read `tts/` source (Containerfile + wrapper) and confirm whether the piper HTTP wrapper has an output-device env var today; if not, identify where to add one (mac-studio/repo)
- [ ] 1.2 On the Pi, `podman exec radiobox-wakeword arecord -L` and `podman exec radiobox-piper aplay -L` to capture the *current* (broken) ALSA enumeration as a baseline (satellite)
- [ ] 1.3 On the Pi, `podman exec radiobox-wakeword cat /etc/asound.conf 2>&1 || echo MISSING` to confirm no in-container ALSA config (satellite)

## 2. Wakeword image fix

- [x] 2.1 Add `/etc/asound.conf` to `satellite/Containerfile` (or a new `satellite/etc/asound.conf` `COPY`'d in) defining `pcm.default` → `hw:0,0` plug fallback and a `pcm.hw_C50` symbolic alias (mac-studio/repo)
- [ ] 2.2 Verify on a local image build that `arecord -L` lists `default` and a `hw:` entry without errors (mac-studio)
- [x] 2.3 Update `host_vars/radiobox-pi.yml` `wake_capture_device` from `plughw:CARD=C50,DEV=0` to `hw:CARD=C50,DEV=0` (mac-studio/repo)
- [ ] 2.4 Bump the wakeword image build so the next `make deploy-pi` ships the new image (verify tag includes git SHA)

## 3. Piper image fix

- [x] 3.1 Add `/etc/asound.conf` to `tts/Containerfile` mirroring the wakeword config (mac-studio/repo)
- [x] 3.2 If the piper HTTP wrapper does not already expose an output-device env var, add `RADIOBOX_TTS_OUTPUT_DEVICE` and thread it through to the playback command (mac-studio/repo)
- [x] 3.3 Add `RADIOBOX_TTS_OUTPUT_DEVICE` to `deploy/ansible/roles/env_rendering/templates/piper.env.j2` (defaulted to empty so existing UTM behavior is unchanged) (mac-studio/repo)
- [x] 3.4 Add `piper_output_device: "hw:CARD=C50,DEV=0"` to `host_vars/radiobox-pi.yml` (mac-studio/repo)
- [ ] 3.5 Verify on a local image build that `aplay -L` lists `default` and a `hw:` entry (mac-studio)

## 4. Gluetun idempotency fix

- [x] 4.1 Change `changed_when: true` to `changed_when: false` on both `podman tag` tasks in `deploy/ansible/roles/gluetun_netns/tasks/main.yml` (mac-studio/repo)
- [ ] 4.2 Smoke on UTM (`make deploy-utm` twice) and confirm the second run shows `changed=0` for these two tasks (vm)

## 5. Verification automation

- [x] 5.1 Extend `deploy/ansible/roles/verification/tasks/main.yml` (or the play under `verify.yml`) with Pi-conditional asserts for: arecord -l shows USB device; audio GID in podman inspect; piper /speak returns 2xx with no `pcm_dmix` error in the journal; orchestrator span reaches `voice.intent` from a scripted wake fixture (mac-studio/repo)
- [x] 5.2 Confirm the new asserts are gated on `inventory_hostname in groups['pi']` so they don't break UTM verify (mac-studio/repo)

## 6. Live deploy + verification on the Pi

- [x] 6.1 `make deploy-pi` to ship rebuilt images and updated config (satellite)
- [x] 6.2 `make verify-pi` and confirm all six checks pass (satellite)
- [x] 6.3 `make deploy-pi` a second time, confirm `changed=0` in PLAY RECAP (idempotency / scenario 6.1 from prior change) (satellite)
- [x] 6.4 `ssh mazhewitt@radiobox-pi sudo reboot`, wait 90s, then `systemctl is-active` for all six services and `make verify-pi` exits 0 (reboot test / scenario 6.2 from prior change) (satellite)
- [x] 6.5 End-to-end smoke: trigger wake word with the Chat 50 mic, confirm piper response is audible on the connected speaker, confirm orchestrator latency span shows `voice.intent` populated (operator-verified)

## 7. Regression check

- [x] 7.1 `make verify-utm` to confirm UTM still passes (especially gluetun idempotency on UTM) (vm)
- [x] 7.2 `make test-from-scratch-deployment` to confirm bootstrap path still passes (mac-studio/repo)

## 8. Sync specs

- [ ] 8.1 At change-archive time, run `/opsx:archive` and choose "Sync now" so `pi-deployment`, `wakeword-packaging`, and `tts-packaging` main specs absorb the deltas
