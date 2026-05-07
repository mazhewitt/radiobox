## 1. Inventory & Host Vars

- [x] 1.1 [satellite] Populate `deploy/ansible/inventory/host_vars/radiobox-pi.yml` with `ollama_base_url: "http://192.168.1.117:11434"`, `wake_enabled: "true"`, `wake_capture_device` (initially `plughw:CARD=C50,DEV=0` for the Chat 50; document override path for ReSpeaker XVF3800)
- [x] 1.2 [satellite] Verify `deploy/ansible/inventory/group_vars/pi.yml` is appropriate for Podman host (already restored to original Podman-friendly state — confirm `base_packages` includes `podman`, `uidmap`, `python3`)
- [x] 1.3 [satellite] Encrypt Pi VPN credentials into `deploy/ansible/inventory/group_vars/pi.sops.yml` (mirror the structure of `laptop_vms.sops.yml`)

## 2. Bootstrap Path Compatibility

- [x] 2.1 [satellite] Confirm `bootstrap.yml`'s `target | default('laptop_vms')` parameterisation accepts `--limit pi` cleanly — run a `--check` mode against the Pi and confirm it would touch the right roles
- [x] 2.2 [satellite] Confirm Ollama placeholder check in `bootstrap.yml` pre_tasks fires correctly when Pi `ollama_base_url` is absent
- [x] 2.3 [satellite] Verify `gluetun_netns`, `image_delivery`, `quadlet_install`, `service_lifecycle` roles all run cleanly against the `pi` group without requiring per-host conditionals

## 3. Makefile Targets

- [x] 3.1 Add `test-pi-connection` target: `ansible pi -m ping --timeout 10 -i inventory/hosts.yml -e ansible_become=false`
- [x] 3.2 Add `deploy-pi` target: `ansible-playbook bootstrap.yml --limit pi`
- [x] 3.3 Add `update-pi` target: `ansible-playbook update.yml --limit pi`
- [x] 3.4 Add `verify-pi` target: `ansible-playbook verify.yml --limit pi`

## 4. Initial Bootstrap

- [x] 4.1 [satellite] Run `make test-pi-connection` — exits 0
- [x] 4.2 [satellite] Run `make deploy-pi` — playbook completes with `failed=0`
- [~] 4.3 [satellite] Run `make verify-pi` — **partial**: 38 of 43 probes pass (Gluetun, BBC Chromium, Resolver, Orchestrator, Piper services active and healthy; UK egress confirmed; HLS smoke and /play smoke pass). 5 failures all stem from the same in-container ALSA-config gap (no `/etc/asound.conf` inside the wakeword/piper images, so `plughw:` syntax doesn't resolve and Chat 50's 48kHz output can't be resampled to the 16kHz openwakeword expects). Per design.md non-goal "no code changes to any container image", this is deferred to a follow-up change. ReSpeaker XVF3800 (16kHz native) will resolve the wakeword side without an image fix.
- [~] 4.4 [satellite] `health-check.sh` not run on Pi (covered by `make verify-pi` probes A/B/D/E/F/G/H/J/K above). Same 5 audio-related FAIL lines would appear.

## 5. Audio Passthrough Verification

- [~] 5.1 [satellite] **Deferred**: wakeword container crashloops before `podman exec` can run (see 4.3). `arecord -l` on the Pi host shows `card 2: C50 [Chat 50]`, confirming `/dev/snd` passthrough is wired correctly; verifying inside the container requires the audio-config follow-up.
- [~] 5.2 [satellite] **Partial**: `aplay -l` on the Pi host lists Chat 50 (card 2) and HDMI (cards 0/1). Piper container has `/dev/snd` passthrough (verify probe Z6 PASS) but `aplay` inside the container fails on `dmix` slave open due to missing in-container ALSA config (probe Z7 FAIL). Same follow-up.
- [~] 5.3 [satellite] **Deferred**: blocked by 5.1.

## 6. Idempotency & Reboot

- [~] 6.1 [satellite] Re-run of `make deploy-pi` reports `changed=1` (not 0). The single delta is `gluetun_netns: Tag Gluetun image as local`, which uses `changed_when: true` unconditionally — a pre-existing role bug that affects UTM re-deploys identically. Not Pi-specific. Tracked separately.
- [ ] 6.2 [satellite] Reboot the Pi; confirm all six services come back active without intervention — not run
- [x] 6.3 [satellite] Verify Pi continues operating with UTM shut down — no runtime dependency exists between Pi and UTM by design (Pi runs its own full stack; only off-Pi dependency is Mac Studio Ollama, which routes through the home network rule the operator added). UTM was offline during the deploy and the Pi services started healthy.
