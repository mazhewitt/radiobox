## 1. Pre-Phase: repo scaffolding (no Pi deploy yet)

- [x] 1.1 [satellite] Add `audio_tee_enabled: false` default to `deploy/ansible/inventory/group_vars/all.yml`
- [x] 1.2 [satellite] Add `audio_tee_enabled: true` override to `deploy/ansible/inventory/host_vars/radiobox-pi.yml`
- [x] 1.3 [satellite] Add `audio_tee_image_tag`, `audio_tee_image_repository`, and `audio_tee_source_rev` derivation to `deploy/ansible/inventory/group_vars/all.yml`, following the per-service pattern used by orchestrator / resolver / piper
- [x] 1.4 [satellite] Add `audio-tee` entry to `deploy/ansible/roles/image_delivery/vars/main.yml` `image_service_paths`, mapping to `crates/radiobox-audio-tee/`, `crates/radiobox-common/Cargo.toml`, `Cargo.toml`, `Cargo.lock`

## 2. Phase 1 — Topology proof on the Pi (snd-aloop + dmix on aloop)

- [x] 2.1 [satellite] Create the snd-aloop modprobe drop-in: `deploy/ansible/roles/<base>/files/snd-aloop.conf` with `snd-aloop\noptions snd-aloop index=10`
- [x] 2.2 [satellite] Add an Ansible task to install `/etc/modules-load.d/snd-aloop.conf` on the Pi and run `modprobe snd-aloop` on first deploy (idempotent on later deploys)
- [x] 2.3 [satellite] Update `satellite/etc/asound.conf` to add `dmix_aloop` (`ipc_key 47114713`, slave `hw:Loopback,0,0`, 48 kHz S16_LE stereo, period 1024, buffer 4096) and `plug_tee` (`type plug; slave.pcm "dmix_aloop"`). Do NOT add `hw_dongle` or any fan-out yet — daemon comes in Phase 2.
- [x] 2.4 [satellite] Sync the same change to `tts/etc/asound.conf` and `resolver/etc/asound.conf` (per the lockstep contract in the file header)
- [x] 2.5 [satellite] Deploy via `make deploy-pi`; verify `lsmod | grep -E '^snd_aloop'` returns a match and `cat /proc/asound/cards` shows a Loopback card at index 10
- [x] 2.6 [satellite] **Phase 1 gate**: start a throwaway aloop drain (`arecord -D hw:Loopback,1,0 -f S16_LE -r 48000 -c 2 > /dev/null &`), then run two `aplay -D plug_tee /tmp/sine.wav &` concurrently — both exit 0; `arecord` captures sane 48 kHz S16_LE stereo PCM containing the mixed sine. Kill the drain after verification. Does NOT validate fan-out.

## 3. Phase 2 — Stable card id, forwarder daemon, fan-out verified

- [x] 3.1 [satellite] Create `deploy/ansible/roles/<role>/files/85-radiobox-dongle.rules` with the udev rule matching `ATTRS{idVendor}=="05ac"`, `ATTRS{idProduct}=="110a"`, setting `ATTR{id}="Dongle"`
- [x] 3.2 [satellite] Add Ansible task to install the udev rule, trigger `udevadm control --reload && udevadm trigger`; reboot the Pi; verify `cat /proc/asound/cards` shows `Dongle` short-id for the Apple dongle
- [x] 3.3 [satellite] Extend `satellite/etc/asound.conf` (and sync to tts/ + resolver/) with `hw_dongle { type hw; card "Dongle"; device 0 }` — referenced by name in the daemon
- [x] 3.4 Scaffold `crates/radiobox-audio-tee/` (Cargo.toml + src/main.rs + Containerfile placeholder); add to workspace `[workspace] members` in root `Cargo.toml`; `cargo build -p radiobox-audio-tee` passes
- [x] 3.5 Add daemon dependencies: `alsa`, `rubato`, `crossbeam-channel`, `tracing`, `tracing-subscriber`, `tracing-journald`, `anyhow`. `cargo build -p radiobox-audio-tee` passes with deps resolved
- [x] 3.6 Implement reader thread: opens `hw:Loopback,1,0` at 48 kHz S16_LE stereo, blocking 1024-frame reads, emits structured tracing event per N periods. Unit test with a mock ALSA source (or integration test that reads from a known-good loopback)
- [x] 3.7 Implement stereo→mono downmix in the reader thread: `out_i16 = ((L as i32 + R as i32) * 23170 + 32768) >> 16` (≈ (L+R)/2 × 0.7071). Unit-test with known stereo inputs including L-only, R-only, and L=R.
- [x] 3.8 Define output worker interface: a struct holding device handle, ALSA write buffer, per-output `delay_ms` ring buffer, current resampler ratio, queue-depth controller state, xrun counter
- [x] 3.9 Implement dongle worker: opens `hw:CARD=Dongle` at 48 kHz S16_LE stereo, consumes mono from channel, promotes mono → dual-mono `[m, m]` just before write, no rate conversion in nominal case (adaptive resampler at ~1.0 ratio comes in 3.13)
- [x] 3.10 Implement XVF worker: opens `hw:CARD=Array` at 16 kHz S16_LE stereo, consumes mono from channel, runs rubato 48k→16k resampler on the mono signal, promotes to dual-mono just before write
- [x] 3.11 Wire reader → bounded `crossbeam-channel` queues (depth 8) → both workers using `try_send` so a stuck worker's queue can backfill without blocking the reader; drop-oldest failsafe on `try_send` rejection
- [x] 3.12 Implement per-output reopen-on-`-ENODEV` loop: catch ALSA error during write, close handle, sleep 5 s, retry open; log discrete error-level event per attempt; do not propagate failure to the reader or sibling worker (per D5/D7)
- [x] 3.13 Implement per-output adaptive resampler control loop (D6): every N=50 periods, sample `snd_pcm_avail`, compare to target depth (initial 4 periods = 4096 frames), nudge resampler ratio by ±0.001%, cap at ±0.5% from nominal; reset ratio on xrun
- [x] 3.14 Wire `xvf_delay_ms` and `dongle_delay_ms` configurable env vars (default 0) into per-output fixed-length ring buffers between queue dequeue and resampler/write
- [x] 3.15 Wire `tracing-journald` subscriber: structured fields per control window + discrete error events. (Full field list deferred to task 4.1; this task just sets up the journald sink.)
- [ ] 3.16 Build the daemon container: write `crates/radiobox-audio-tee/Containerfile` (multi-stage Rust build mirroring the orchestrator Containerfile); run `podman build` locally and confirm image is produced
- [ ] 3.17 [satellite] Create `deploy/ansible/roles/quadlet_install/templates/radiobox-audio-tee.container.j2` with: image reference `localhost/radiobox-audio-tee:{{ audio_tee_image_tag }}`, `AddDevice=/dev/snd`, `IPCNamespace=host`, `GroupAdd=audio`, `Restart=on-failure`, `RestartSec=5`, `After=sound.target systemd-modules-load.service`, env vars for `RADIOBOX_AUDIO_TEE_XVF_DELAY_MS` (initial 0), and the D6 control-loop tunables
- [ ] 3.18 [satellite] Gate the template + container build on `audio_tee_enabled: true` so the daemon is skipped on UTM
- [ ] 3.19 [satellite] Deploy: `make deploy-pi`. Verify `systemctl is-active radiobox-audio-tee.service` returns `active`. Daemon journald log shows reader opened, both workers opened, no `-ENODEV` retries on first start
- [ ] 3.20 [satellite] **Phase 2 gate (load-bearing)**: (a) udev card-id `Dongle` persists across reboot; (b) `aplay -D plug_tee /tmp/sine.wav` produces audible 1 s tone through the A10; (c) `cat /proc/asound/Array/pcm0p/sub0/status` shows `RUNNING` during playback (XVF endpoint receiving samples); (d) `xvf_host` reports `AEC_FAR_EXTGAIN` non-zero — **if zero, halt and refile per design.md Open Q2 (this means the chip's open-air-jack disconnect has zeroed the gain and AEC is dead)**

## 4. Phase 3 — Instrumentation + D6 parameter calibration

- [ ] 4.1 Extend the daemon's per-control-window structured log entry to emit all required fields: `xrun_count_dongle`, `xrun_count_xvf`, `queue_depth_dongle`, `queue_depth_xvf`, `resampler_ratio_dongle`, `resampler_ratio_xvf`, `reopen_events_dongle`, `reopen_events_xvf`, `period_us_dongle`, `period_us_xvf`
- [ ] 4.2 Add discrete error-level log lines at the moment of occurrence: `event="xrun"` per output, `event="reopen_attempt"` + `event="reopen_success"` per output, `event="resampler_cap_saturated"` after 10 consecutive control windows at the ±0.5% cap
- [ ] 4.3 [satellite] Rebuild + redeploy. Run a 5-minute mpv playback through `plug_tee`. Verify `journalctl -u radiobox-audio-tee.service --output=json --since "5 min ago" | jq -r 'select(.MESSAGE != null) | .MESSAGE' | head -1` parses as JSON with all required fields
- [ ] 4.4 [satellite] Run a 30-min mpv playback through `plug_tee`. Tune D6 parameters (N, target queue depth, adjustment magnitude, ±cap) against observed drift; commit tuned values as defaults in the Quadlet env section
- [ ] 4.5 **Phase 3 gate**: structured logs complete and queryable; D6 parameters committed; no resampler cap saturation events under healthy device conditions

## 5. Phase 4 — Mono-downmix verification, AEC alignment, soak

- [ ] 5.1 Write a helper script `deploy/scripts/xvf_aec_calibrate.sh` (or equivalent) that drives `xvf_host` to configure the chip's `AUDIO_MGR_OP_*` mux to expose the internal AEC reference channel on a captureable XVF endpoint position
- [ ] 5.2 [satellite] **Mono-downmix end-to-end verification**: generate a stereo WAV with L = 1 kHz sine, R = 0 (silence). Play through `plug_tee`. Capture the chip-internal AEC reference channel via the mux configured in 5.1. Confirm: the captured reference contains the 1 kHz sine attenuated by ~9 dB (the −3 dB downmix headroom from the 1/√2 factor combined with the −6 dB from the (L+R)/2 average where R=0 halves L — combined: L/2 × 0.7071 ≈ 0.354·L). Confirms downmix is in the path and the chip uses the daemon's mono signal as reference
- [ ] 5.3 [satellite] **AEC alignment calibration**: generate a 50 ms 1 kHz burst through `plug_tee`. Capture simultaneously the chip-internal AEC reference AND the chip-internal mic channel via the mux. Cross-correlate; identify peak lag. This is the value to commit as `RADIOBOX_AUDIO_TEE_XVF_DELAY_MS`
- [ ] 5.4 [satellite] Update `radiobox-audio-tee.container.j2` env: set `RADIOBOX_AUDIO_TEE_XVF_DELAY_MS=<calibrated value>`. Redeploy daemon. Re-run the cross-correlation from 5.3; confirm the peak lag is now near zero
- [ ] 5.5 [satellite] **2-hour soak — Radio 3 (BBC)**: continuous mpv playback through `plug_tee`. Fire "hey jarvis stop" wake-word at minutes 5, 30, 60, 120 at conversational volume. **At minute 90, while loud audio is playing, step the dongle CTL up 20% via `amixer -D hw:CARD=Dongle` then back down, then fire wake** (Option-A volume probe). Capture metrics throughout
- [ ] 5.6 [satellite] **30-min soak — Spotify (librespot)** through `plug_tee`. Same wake-test cadence (minutes 5, 15, 30)
- [ ] 5.7 [satellite] **Phase 4 gate**: zero daemon restarts during both soaks; per-output queue-depth p95 within ±2 periods of target; AEC-reference-to-mic causal delay measured at the start vs end of the 2-hour run differ by <30 ms; wake confidence at each test ≥ `wire-xvf3800-mic` task 5.4 baseline; false-reject AND false-accept rates against a representative-utterance test set ≤ baseline. If any criterion fails, halt and decide whether to revert or tune further

## 6. Phase 5 — Production cutover

- [ ] 6.1 [satellite] **IPC namespace audit**: inspect every Quadlet template under `deploy/ansible/roles/quadlet_install/templates/` that writes to `plug_tee` — `radiobox-satellite`, `radiobox-piper`, `radiobox-orchestrator`, `radiobox-librespot`. Add `IPCNamespace=host` to any template missing it
- [ ] 6.2 Add a check to `make verify-pi` (or its underlying playbook) that asserts `podman inspect <container> | jq -r '.[0].HostConfig.IpcMode'` returns `host` for each plug_tee writer container plus `radiobox-audio-tee`. Fail loudly with the offending container name on any private namespace
- [ ] 6.3 **D14 volume decision**: review Option A (retarget `resolver_alsa_device` to `hw:CARD=Dongle`) vs Option B (degraded mode) given Phase 4 Option-A probe results. Commit the choice with a one-line rationale in the daemon README
- [ ] 6.4 [satellite] **If Option A**: update `deploy/ansible/inventory/host_vars/radiobox-pi.yml` — set `resolver_alsa_device: "hw:CARD=Dongle"`, set `resolver_alsa_mixer_control` to the dongle's amixer control name (verified via `amixer -D hw:CARD=Dongle scontrols`), set `xvf3800_init_pcm_baseline: 100` (pin chip volume at unity for AEC stability)
- [ ] 6.5 [satellite] **If Option B**: update orchestrator config so `playback_control` louder/quieter intents return a polite TTS response ("volume not available on this setup right now") and file a follow-up issue tracking the proper retarget
- [ ] 6.6 [satellite] Add `After=radiobox-audio-tee.service` to the satellite, piper, orchestrator, and librespot Quadlet unit `[Unit]` sections so writer services don't try to open `plug_tee` before the daemon is consuming the loopback
- [ ] 6.7 [satellite] **Repoint the 5 host_vars playback knobs** in `radiobox-pi.yml` to `plug_tee`: `wake_ack_device`, `piper_output_device`, `wake_chime_device`, `resolver_playback_device`, `librespot_alsa_device`. Update the comments to reflect the new sink shape (point at design.md / proposal.md)
- [ ] 6.8 [satellite] Deploy: `make deploy-pi`. All eight containers reach `active`. Daemon journald shows steady-state operation (no xruns, no reopens) within 60 s
- [ ] 6.9 [satellite] **Verify `audio-duck-on-wake` behaviour**: trigger wake during loud playback. Confirm playback ducks audibly. If the existing ducking implementation targets `hw:CARD=Array` and no longer affects physical loudness, add a delta requirement to this change's `audio-duck-on-wake` spec OR raise a follow-up issue (per proposal "In scope but consequence-driven")
- [ ] 6.10 [satellite] Smoke tests: voice "play radio 4" → audible BBC through A10; voice "hey jarvis stop" → wake fires and audio stops; voice "louder" → behaviour matches D14 choice (Option A: louder; Option B: polite "not available" TTS); voice "play some jazz on spotify" → librespot plays through `plug_tee`; timer chime fires audibly without self-waking
- [ ] 6.11 [satellite] **Phase 5 gate**: `make verify-pi` returns green; all smoke tests pass; journald shows no daemon restarts, no IPC namespace warnings, no xrun bursts in the first 30 min of production traffic

## 7. Documentation, observability finishing, scratch issue closure

- [ ] 7.1 Write `crates/radiobox-audio-tee/README.md` documenting: the architecture (link to design.md D5), env-var knobs (`RADIOBOX_AUDIO_TEE_XVF_DELAY_MS`, D6 tunables), failure semantics, journald field reference, and pointers to the calibration script
- [ ] 7.2 Write `deploy/ansible/roles/<audio_tee_role>/README.md` documenting: the required hardware cabling (XVF jack disconnected, Apple dongle wired into A10 Aux In, powered USB-C hub providing Pi PD), the udev rule, the snd-aloop module dependency, the IPC namespace audit, and the full rollback procedure (D10)
- [ ] 7.3 Extend `make verify-pi` health checks: `systemctl is-active radiobox-audio-tee.service`; daemon has emitted a structured log line in the last 60 s; no xrun events in the last 5 min; queue-depth p95 fields present and within ±2 periods of target
- [ ] 7.4 Update `.scratch/xvf3800-tee-aec-reference-external-dac-playback/README.md` with the outcome: tee architecture validated via the aloop + Rust forwarder + mono downmix shape; closes when this change archives. Cross-link to `add-audio-tee-forwarder`
- [ ] 7.5 Update memory `project_pi_audio_three_sinks` (now four+ sinks, all routed through `plug_tee`) and add a new memory `project_audio_tee_daemon` summarising the architecture in 1–2 paragraphs so future agents pick it up cold
