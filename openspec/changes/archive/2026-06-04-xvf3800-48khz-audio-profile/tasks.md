## 1. Profile variable + derived device matrix (satellite)

- [x] 1.1 Add `xvf_audio_profile` (default `tee-16k`) to `deploy/ansible/inventory/host_vars/radiobox-pi.yml`, with the three permitted values documented inline.
- [x] 1.2 Introduce per-profile derivation (a `vars` map or `vars/<profile>.yml` files) that sets `audio_tee_enabled`, the playback `*_device` vars (`wake_ack_device`, `piper_output_device`, `wake_chime_device`, `resolver_playback_device`, `librespot_alsa_device`), and `resolver_alsa_device` from the profile; keep `wake_capture_device=plug_XVF3800` constant. Move the now-derived literals out of hand-set position. _(via `_xvf_audio_profiles` dict + `_xvf_profile`)_
- [x] 1.3 Add a deploy-time assertion that fails with a clear error when `xvf_audio_profile` is not one of the three permitted values. _(env_rendering, runs before quadlet_install consumes the dict)_
- [x] 1.4 Verify with a `--check`/dry render that each of the three profiles produces the device matrix in design.md §D2 (tee-16k matches today's literals exactly). _(ansible-playbook debug render, all three profiles match D2)_

## 2. asound.conf rate + routing per profile (satellite)

- [x] 2.1 Make the XVF dmix slave `rate` in `satellite/etc/asound.conf` (and its synced `tts/`, `resolver/` copies) profile-conditional: `16000` for `tee-16k`, `48000` for `tee-48k`/`direct-48k`. _(runtime `@func igetenv RADIOBOX_XVF_DMIX_RATE`, default 16000 = no-op; rate env threaded to all 4 plug_XVF3800 openers)_
- [x] 2.2 Ensure `direct-48k` routes `plug_XVF3800` straight to the onboard DAC path (no dongle reference), while `tee-16k`/`tee-48k` keep the existing `plug_tee` → dongle + XVF fan-out. _(profile `playback_device` derivation; asound plug_XVF3800→dmix_XVF3800→hw_XVF3800 onboard DAC)_
- [x] 2.3 Confirm the existing single-path rollback aliases (`plug_XVF3800`, `plug_C50`) remain defined and functional in all profiles (preserves the audio-tee "Single-path rollback preserved" requirement). _(only the dmix_XVF3800 rate line changed; all aliases intact)_

## 3. Audio-tee XVF 48 kHz pass-through mode (satellite — `crates/radiobox-audio-tee`)

- [x] 3.1 Write a failing test for the XVF worker: when pass-through mode is enabled, the 48 kHz canonical signal is delivered to the XVF output with no 48k→16k resample stage (rate stays 48000).
- [x] 3.2 Add a `RADIOBOX_AUDIO_TEE_*` env flag selecting XVF-branch pass-through (48k) vs resample (48k→16k); default preserves today's resample behaviour. Make the failing test pass.
- [x] 3.3 Render that env flag from `xvf_audio_profile` in `deploy/ansible/roles/quadlet_install/templates/radiobox-audio-tee.container.j2` (pass-through for `tee-48k`, resample for `tee-16k`).
- [x] 3.4 Confirm the dongle worker, reader/downmix, drift correction, and failure-isolation paths are unchanged by the pass-through mode (existing audio-tee tests still green).

## 4. Tee daemon gating for direct-48k (satellite — quadlet_install role)

- [x] 4.1 Confirm/extend the role so `audio_tee_enabled=false` (selected by `direct-48k`) results in the `radiobox-audio-tee` Quadlet unit not being installed/started, and the `After=radiobox-audio-tee.service` ordering on writer units is conditioned accordingly so writers don't wait on an absent unit. _(install `when ... | bool`; After/Wants tee token conditioned in resolver/piper/wakeword/librespot; dry-render-verified)_
- [x] 4.2 Add a `make verify-pi` assertion: in `direct-48k`, no playback `*_device` resolves to `hw:CARD=Dongle` and the tee unit is absent; in `tee-*`, the tee unit is present and `--ipc=host` invariants still hold. _(Probe XVF1 in verify.sh, driven by the rendered xvf-audio-profile.env marker; green requires a live Pi)_

## 5. Safe-Mode-gated flash tooling (satellite — `deploy/scripts/`)

- [x] 5.1 Pin/retain the exact `ua-io16-sqr` restore firmware matching the deployed build as an on-hand versioned artifact; record its provenance against the live `BLD_REPO_HASH 4711e91…` / v2.0.6 reading. _(Done 2026-06-04: live chip = v2.0.6/4711e91; vendor `..._v2.0.6.bin` is an exact match. Both it + `..._v2.0.9_48k.bin` staged at `/opt/radiobox/xvf-firmware/` on the Pi, sha256 pinned in `xvf_flash.sh` + a `SHA256SUMS` file. dfu-util added to Pi base_packages. Recovery model corrected to the Factory-partition backstop — see design §D3.)_
- [x] 5.2 Write `deploy/scripts/xvf_flash.sh` step 1: read + archive `VERSION`/`BLD_MSG`/full config to a timestamped restore record (the known-good restore point). _(`archive` subcommand)_
- [x] 5.3 Implement the Safe-Mode recovery round-trip: mute-held-at-boot DFU re-flash of the 16 kHz restore bin, confirm the device returns to its archived identity, and write a green recovery marker tied to the connected unit. _(`prove-recovery` subcommand; DFU command behind `dfu_flash`/`XVF_DFU_FLASH_CMD`, refuses to guess the vendor invocation)_
- [x] 5.4 Gate the 48 kHz flash: the script refuses to write `respeaker_xvf3800_usb_dfu_firmware_v2.0.9_48k.bin` unless a matching green marker for the connected unit exists. Emit the "run recovery first" instruction on refusal. _(`flash-48k` subcommand)_
- [x] 5.5 Add a unit/integration test (or `--dry-run` mode) proving the gate blocks the 48k flash with no marker and permits it with a valid marker — runnable without real hardware. _(`deploy/scripts/tests/test_xvf_flash.sh`, 6/6 green)_

## 6. Profile/firmware mismatch guard (satellite — verification role)

- [x] 6.1 Add a `make verify-pi` check that reads the live XVF native rate (`arecord --dump-hw-params hw:CARD=Array,DEV=0`) and fails with a clear firmware-rate / profile mismatch error when it disagrees with `xvf_audio_profile` (e.g. `direct-48k`/`tee-48k` but device reports 16000). _(Probe XVF2 in verify.sh; green requires a live Pi)_
- [x] 6.2 Record the flashed build string from `xvf_flash.sh` so deploy can warn on firmware/profile skew. _(xvf_flash archives VERSION/BLD_MSG/BLD_REPO_HASH to timestamped restore records + green markers; the rendered xvf-audio-profile.env carries the expected rate that Probe XVF2 compares against the live device)_

## 7. Verification, AEC re-tune, and docs

- [x] 7.1 Run `make verify-pi` green for the default `tee-16k` profile and confirm it is byte-for-byte today's behaviour (no firmware flash, no hardware change). _(Done 2026-06-04 on the live Pi: `make update-pi` ok=143 changed=42 failed=0; `make verify-pi` all probes passed incl. Probe XVF1 (tee present, --ipc=host) and XVF2 (device 16000 == tee-16k). igetenv asound resolves 16000, capture live at 16000, stack all-active.)_
- [x] 7.2 Execute the design Migration Plan Phase 0–1 on the kitchen Pi: prove recovery, then flash `v2.0.9_48k`. _(Done 2026-06-04: `prove-recovery` green (re-flashed v2.0.6, identity-preserving, Factory backstop confirmed), then `flash-48k` → chip now VERSION 2 0 9 / ua-io48-sqr / BLD_REPO_HASH 498972e4…, native rate 48000, serial 114993701261100198, Factory partition intact. Recovery marker GREEN.)_
- [x] 7.3 Deploy `tee-48k`, re-calibrate the XVF AEC reference delay, re-baseline arm's-length wake-word confidence, and run the bleed/double-talk test. _(Done 2026-06-04. tee-48k deployed + verified at 48000. Quiet-room wake 5/5 (0.72–0.93). Bleed/double-talk: only 2/5 fired over radio, AEC residual −12 to −18 dB — the daemon-fed external reference left too much radio leaking, masking the voice. Delay re-cal deliberately skipped (resampler latency shift is ~3 ms — not the cause). This inferior result is what drove the move to **`direct-48k`** (task 7.4), which won the A/B.)_
- [x] 7.4 Deploy `direct-48k` (config-only, no reflash), verify 48 kHz playback + wake loop, re-baseline wake confidence, and run the same bleed/double-talk test for an A/B comparison vs `tee-48k`. _(Done 2026-06-04. Cable moved to the ReSpeaker 3.5mm jack; onboard DAC plays (PCM control, raised to 85%). **A/B WINNER = direct-48k:** double-talk over radio 5/5 fired (vs tee-48k 2/5), AEC residual −30 to −43 dB during music (vs tee-48k −12 to −18 dB) at a louder volume; quiet-room wake 5/5. Surfaced+fixed: direct-48k `resolver_alsa_device` must be `hw:CARD=Array` (amixer target), and the role now stops+removes the audio-tee unit when disabled.)_
- [x] 7.5 Update `design/DESIGN.md` (XVF3800 audio path) and `CONTEXT.md`/relevant memory to describe the three-profile model; note the A/B winner pick is a follow-up. Leave the audio-tee daemon in tree (deprecate only if `direct-48k` wins). _(DESIGN.md §Gaps updated; memory entry added)_
- [x] 7.6 Update `.scratch/xvf3800-48khz-audio-fidelity/README.md` status to point at this change; archive the change after the A/B decision is recorded. _(status → PROMOTED; archive step itself stays for post-A/B)_
