## Why

The XVF3800's `ua-io16-sqr` firmware caps the on-chip DAC at 16 kHz, so music played through the kitchen A10 MkII W loses everything above 8 kHz. The Seeed `ua-io48-sqr` firmware rebuild has been requested and is shelved indefinitely (see `xvf3800-48khz-audio-fidelity` scratch). The interim fix — explored in `.scratch/xvf3800-tee-aec-reference-external-dac-playback/` — is to **tee** the playback stream: the chip still receives the audio over USB as its AEC reference, but a 48 kHz external DAC (Apple USB-C → 3.5 mm dongle, A2049, `05ac:110a`) physically drives the A10.

A pure-ALSA implementation is structurally impossible (empirically validated on the Pi, 2026-05-25). The fan-out triangle: **dmix** requires an `hw` slave, **multi** requires uniform slave rates, and the two USB cards are rate-locked at different rates (16 kHz vs 48 kHz). No combination of ALSA config primitives satisfies "concurrent writers AND mismatched-rate fan-out" simultaneously. The minimum-additional-moving-part fix is a small userspace forwarder daemon bridged to ALSA via a kernel loopback (snd-aloop), which dissolves the triangle by moving fan-out + rate conversion out of ALSA's config layer and into normal Rust code.

## What Changes

The change introduces a new userspace daemon, a new kernel module dependency, a new container, and a rewrite of the satellite's playback asound.conf topology. **Roll-out is explicitly phased** — each phase is a separate gate, and the satellite's playback knobs only repoint to the new sink after the daemon has soaked successfully.

**Topology (target end-state):**

```
apps (mpv, piper, librespot, canned, chime)
  └─► plug_tee  ──►  dmix_aloop  ──►  hw:Loopback,0,0   (writer side, stereo 48k)
                                          ║
                                      [kernel snd-aloop]
                                          ║
                                      hw:Loopback,1,0   (reader side, stereo 48k)
                                          │
                                          ▼
                                  [radiobox-audio-tee daemon]
                                          │
                                  stereo → mono downmix
                                  (L+R)/2 with -3 dB headroom
                                          │
                              ┌───────────┴───────────┐
                              ▼                       ▼
                           dual-mono                dual-mono
                       (mono on L & R)          (mono on L & R)
                           at 48k                   resample → 16k
                              │                       │
                              ▼                       ▼
                       hw:CARD=Dongle           hw:CARD=Array
                       (Apple A2049,             (XVF3800; chip uses
                        drives A10)               L as AEC reference,
                                                  ignores R)
```

**Why mono is mandatory.** The XVF3800's on-chip AEC uses only the **left channel** of its USB input as the far-end reference (XMOS firmware spec, audio pipeline doc). True-stereo fan-out would let the dongle play L+R acoustically while the chip's AEC sees only L as reference — any content that differs between channels (right-only instruments, stereo widening, reverb, inter-channel phase) becomes uncancellable noise, and wake-word performance under stereo playback degrades unpredictably. Downmixing in the daemon makes the world consistent: the chip's reference exactly matches what the mic acoustically hears. There is no subjective fidelity cost here either: the A10 MkII W is a single-speaker monitor — it has no stereo image to lose. The daemon writes dual-mono to the dongle's stereo output; the A10 receives the same content on L and R as it does today. Stereo return-path is a separate future change only meaningful if/when the satellite drives a multi-speaker rig with a matching far-end reference for both acoustic channels.

**New artefacts:**

- New Rust crate `crates/radiobox-audio-tee` — forwarder daemon (~400–600 lines). One input reader (stereo from loopback), stereo→mono downmix in the reader, one independent output worker per sink consuming mono frames and writing dual-mono to its stereo USB device, bounded queues between reader and workers, per-output adaptive resampling against each output's own hw clock, per-output failure isolation. Uses `alsa` + `rubato` crates.
- New Quadlet container `radiobox-audio-tee.container` deployed via existing `quadlet_install` role. `--device=/dev/snd`, `--ipc=host`.
- New `/etc/modules-load.d/snd-aloop.conf` on the Pi only. UTM does not run the audio-tee daemon (no XVF3800, no dongle — a degenerate single-output daemon there would be a fictional codepath, see design.md Open Q6). The `feedback_pi_mirrors_utm` invariant holds at the orchestration/skills layer but does not extend to the daemon; UTM keeps the existing `plug_XVF3800` → HDA Intel direct path.
- New `/etc/udev/rules.d/85-radiobox-dongle.rules` pinning the Apple A2049 dongle (`05ac:110a`) to ALSA card id `Dongle` — required so the asound.conf and daemon both refer to `hw:CARD=Dongle`, not the fragile auto-assigned single-letter `A`. Must be in place and verified before Phase 5 cutover.
- New asound.conf aliases: `hw_dongle` (→ `hw:CARD=Dongle`), `dmix_aloop`, `plug_tee`. Existing `plug_XVF3800`, `plug_C50` aliases preserved as rollback paths.

**Modified artefacts:**

- `satellite/etc/asound.conf` (and the synced copies at `tts/etc/asound.conf`, `resolver/etc/asound.conf`).
- `deploy/ansible/inventory/host_vars/radiobox-pi.yml` — 5 playback knobs repointed (final phase only): `wake_ack_device`, `piper_output_device`, `wake_chime_device`, `resolver_playback_device`, `librespot_alsa_device`. Capture and CTL devices unchanged. CTL device behaviour at cutover decided in Phase 5 (see "Volume at cutover" below).
- `deploy/ansible/inventory/group_vars/all.yml` — add `audio_tee_image_tag` (derived from `audio_tee_source_rev`).
- `deploy/ansible/roles/image_delivery/vars/main.yml` — add `audio-tee` to `image_service_paths`.
- All Quadlet templates for **plug_tee writers** (`radiobox-satellite.container.j2`, `radiobox-piper.container.j2`, `radiobox-orchestrator.container.j2`, `radiobox-librespot.container.j2`, and any voice-timer-chime path) MUST carry `--ipc=host` and bind-mount the satellite asound.conf. dmix on aloop uses SysV shared memory keyed by `ipc_key`; per `project_alsa_dmix_ipc_namespace`, any container in a private IPC namespace silently creates its own dmix instance and contends on the hw slave. Audit + fix all writer containers in Phase 5.
- systemd ordering: `radiobox-audio-tee.service` `Wants/After=` USB sound card target; satellite/piper/orchestrator/librespot service units `After=radiobox-audio-tee.service`.

**Volume control at cutover (Phase 5 decision required, one of):**

- **Option A — retarget physical volume to the dongle.** Repoint `resolver_alsa_device` from `hw:CARD=Array` to `hw:CARD=Dongle`, update `resolver_alsa_mixer_control` from `PCM` to whatever amixer enumerates on the dongle. Voice "louder/quieter" controls the audible A10 path. AEC reference gain at the chip stays at unity (`xvf3800_init_pcm_baseline` pinned at 100%).
- **Option B — temporarily degraded mode.** Disable voice volume commands (orchestrator returns a polite "not yet" response). Loudness controlled manually via the A10 dial. Document as a known regression with a follow-up change tracking the proper retarget.

Either is acceptable for cutover — one of them MUST be chosen before Phase 5 begins. Both have to keep `AEC_FAR_EXTGAIN` aligned with physical loudness (Option A: drives the dongle, leaves chip at unity; Option B: chip pinned at unity, dongle controlled by hand) so AEC stays calibrated.

**Phased rollout (the change's structure — see design.md for gate criteria):**

1. **Phase 1 — Topology proof (narrow).** Install snd-aloop on the Pi, add aloop + dmix to asound.conf. With a throwaway loopback drain (`arecord -D hw:Loopback,1,0 > /dev/null`), prove (a) two concurrent `aplay -D plug_tee` instances succeed without contention, and (b) the capture side of the loopback receives sane 48 kHz stereo PCM. **Does NOT validate fan-out or resampling** — that's Phase 2's job. No daemon, no service changes, no host_vars repoint.
2. **Phase 2 — Forwarder daemon + stable card id.** udev rule for `05ac:110a` → `hw:CARD=Dongle` in place and verified across a reboot. Build the Rust crate. Deploy as a Quadlet container. Validate fan-out: a single `aplay` through `plug_tee` produces audible 48 kHz on the A10 AND samples land in the XVF3800's playback endpoint at 16 kHz. Verify `AEC_FAR_EXTGAIN` stays non-zero with the chip's jack disconnected (scratch README §3 open question #2 — load-bearing for the whole scheme).
3. **Phase 3 — Instrumentation.** Add structured journald logs for: xrun count per output, drift in ms between dongle and XVF3800 buffer levels, read/write timing per period, queue depth per output worker, device reopen events. Use these to calibrate drift-correction thresholds (master = dongle, slave = XVF resampling ratio adjustment).
4. **Phase 4 — Soak + AEC alignment.** 30-min then 2-hour continuous playback (Radio 3 first, Spotify second) with wake-word capture active. Measure per-output acoustic latency and configure per-output `delay_ms` so the AEC reference at the chip's USB-IN aligns with what the mic actually hears (within the chip's adaptive delay tracker window, ~50 ms). Validate: wake fires during music at conversational volume **AND wake false-reject/false-accept rate does not regress** vs the current 16 kHz baseline (`wire-xvf3800-mic` task 5.4 numbers); drift stays bounded (p95 < 30 ms over the 2-hour run); no audible dropouts; no daemon restarts.
5. **Phase 5 — Cutover.** Prerequisites: udev card id verified across a reboot (Phase 2), AEC alignment soak passed (Phase 4), volume strategy decided (Option A or B above), all writer containers audited for `--ipc=host`. Repoint the 5 host_vars playback knobs to `plug_tee`. Verify `audio-duck-on-wake` still ducks the audible path (may need a delta to that capability — see Impact). Old `plug_XVF3800` aliases remain in asound.conf as a documented rollback. `make verify-pi` green.

**Hardware change (required, manual, pre-Phase 4):**

- XVF3800's 3.5 mm output physically disconnected from the A10's Aux In.
- Apple USB-C → 3.5 mm dongle wired in its place (USB-C end into the Pi via a USB-C → A adapter, currently via a powered USB-C hub that also provides PD power to the Pi 5 — see `project_pi_usb_hub_dongle_diagnosis_deferred` for the still-open port-vs-power-budget question).
- The chip's on-chip DAC continues to drive its now-disconnected jack into open air — harmless, and required to keep `AEC_FAR_EXTGAIN` non-zero per XMOS UG §4.2.6.

## Capabilities

### New Capabilities

- `audio-tee`: a userspace forwarder daemon that fans out a single ALSA playback sink (`plug_tee`) to multiple physical sound cards at different sample rates, with concurrency provided by `dmix` over a kernel `snd-aloop` device. Owns the daemon's lifecycle, failure semantics (per-output xrun recovery, drift management between independent USB clocks), the asound.conf shape for `plug_tee`/`dmix_aloop`, the snd-aloop kernel module dependency, and the systemd ordering that ensures the daemon is running before any service writes to `plug_tee`.

### Modified Capabilities

- `pi-deployment`: adds an eighth container (`radiobox-audio-tee`) to the canonical Pi container stack, adds the `snd-aloop` kernel module to the base requirements loaded at boot, adds the Apple USB-C → 3.5 mm dongle (`05ac:110a`) as a required hardware peripheral on the Pi 5 satellite, and adds a manual cabling step (XVF3800 3.5 mm jack disconnected, dongle wired into A10 Aux In).

## Impact

**Latency budget:**
- Added: ~125 ms between an app's PCM write and audible output (aloop transit + dmix buffer + daemon read/write + 2× output card buffer at 1024-frame periods).
- Accept: voice-turn UX is gated by the orchestrator/LLM (multi-second), not by sub-second audio latency.

**Failure modes:**
- Daemon crash → audio stalls until systemd restart (~500 ms target). Mitigated by `Restart=on-failure` and the orchestrator's existing piper-fallback paths.
- Dongle unplugged → daemon detects, logs loudly, continues writing to XVF3800 only (silent A10 but wake still works).
- XVF3800 USB drop → daemon detects, logs loudly, continues writing to dongle (audible playback but no AEC reference; wake degrades during playback until the chip re-enumerates).

**Operational surface:**
- New journald log stream from `radiobox-audio-tee.service` (structured fields for xruns/drift/timing).
- `make verify-pi` gains an audio-tee health check (daemon process up, both outputs open, no recent xruns).

**In scope but consequence-driven (handled during the phased rollout):**

- **`audio-duck-on-wake` verification.** Current implementation likely targets `hw:CARD=Array` (the XVF3800). After cutover, ducking must reduce the audible path (dongle). Phase 5 validates; if the existing implementation doesn't duck correctly, this change includes a delta to the `audio-duck-on-wake` capability to point it at the dongle CTL.
- **Volume control behaviour at cutover.** See "Volume at cutover" above — one of Option A (retarget to dongle CTL) or Option B (degraded mode + follow-up) must ship as part of Phase 5.
- **Stable dongle ALSA card id.** udev rule for `05ac:110a` → `hw:CARD=Dongle` is now a Phase 2 prerequisite, not a deferred follow-up.

**Out of scope (separate follow-ups):**

- Fully-featured voice volume retargeting beyond the minimum cutover behaviour above — e.g. coupling chip `AEC_FAR_EXTGAIN` to dongle CTL changes for AEC tracking, or a unified `radiobox-volume` daemon abstracting both devices. Separate change.
- Migration to `ua-io48-sqr` if/when Seeed publishes 48 kHz firmware — at that point the daemon's resampling branch can be removed and both outputs collapse to 48 kHz passthrough.
- Pi USB hub vs original PSU root-cause for the XVF3800 flapping observed pre-deployment (see `project_pi_usb_hub_dongle_diagnosis_deferred`).
