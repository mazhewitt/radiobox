## Why

The kitchen Pi currently runs through a Jabra Chat 50 (CARD=C50): conference-table USB speakerphone, fixed-tune AEC, ~2 m mic range, built-in speaker. The ReSpeaker XMOS XVF3800 4-mic array (ordered 2026-05-12, see memory `project_hardware_respeaker_xvf3800`) is a strict upgrade — 4-mic 360° far-field (5 m), DNN noise suppression, beamforming + DoA, and a tunable on-chip AEC (`xvf_host AUDIO_MGR_*`). Pairing it with an Audio Pro A10 MkII W (52 W Class-D, BMR + woofer + passive radiators) via the 3.5 mm AUX makes the kitchen audio chain "actual HiFi-grade" rather than "conference-call-grade".

This change is also the hardware-integration step that finally satisfies the wake-word-loop spec's standing "AEC reference stream includes post-duck playback level" requirement (currently asserted but unimplemented — see [`openspec/specs/wake-word-loop/spec.md`](../../specs/wake-word-loop/spec.md) §"AEC reference stream"). Closing it lets us retire the radio-bleed-during-wake workaround tracked in [`.scratch/preroll-radio-bleed-needs-aec/`](../../../.scratch/preroll-radio-bleed-needs-aec/).

Phase 3 (on-VM containers) is otherwise stable; this is a Pi-only hardware swap with no orchestrator or resolver code change. The mac-studio / VM layers are untouched.

## What Changes

- Add a `plug_XVF3800` ALSA alias family to [`satellite/etc/asound.conf`](../../../satellite/etc/asound.conf) mirroring the existing `plug_C50` block (asymmetric duplex: capture → direct `hw_XVF3800`; playback → `dmix_XVF3800` for multi-writer mixing). Add a dedicated `plug_XVF3800_chime` alias for the voice-timers chime sink.
- Switch all six Pi audio device knobs in [`deploy/ansible/inventory/host_vars/radiobox-pi.yml`](../../../deploy/ansible/inventory/host_vars/radiobox-pi.yml) from `plug_C50*` to `plug_XVF3800*`: `wake_capture_device`, `wake_ack_device`, `wake_chime_device`, `piper_output_device`, `resolver_playback_device`, `librespot_alsa_device`, `resolver_alsa_device`.
- Keep `wake_hardware_aec: "true"` (already set for C50; XVF3800 also has hardware AEC, same gate).
- Add a one-shot `xvf_host` initialisation step to the satellite container's startup (or, preferred, a one-time Ansible task) that sets the AEC tuning baseline (`AUDIO_MGR_REF_GAIN`, `AUDIO_MGR_SYS_DELAY`, `PP_DTSENSITIVE`, output volume) and calls `save_configuration 1` so the device boots into known-good settings even if it's repowered separately from the Pi.
- Pipe XVF3800's 3.5 mm headphone jack into the A10 MkII W's AUX input. The A10 becomes a dumb amplified speaker — its WiFi/BT inputs MUST stay unused, because the XVF3800's AEC reference is the signal it sends to the jack; anything reaching the A10 via WiFi/BT bypasses the reference path and AEC would fail on that audio.
- Keep the existing `plug_C50*` aliases in `asound.conf` for one release as a rollback path. C50 can be unplugged but the aliases stay so reverting the host_vars and re-plugging restores the previous setup with no rebuild.
- Validate `.scratch/preroll-radio-bleed-needs-aec/` closure: dispatch a "hey jarvis stop" while Radio 4 plays at high volume; the captured WAV's ASR transcript should contain "hey jarvis stop" with no radio bleed. Close the scratch issue with the transcript.

This is **NOT** a BREAKING change to any orchestrator/resolver API surface: the alias swap is config-only. Container images do not need rebuilding (the asound.conf change is baked into the satellite image; deployment re-renders it).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `wake-word-loop`: adds a Pi-on-XVF3800 validation scenario under the existing "AEC reference stream includes post-duck playback level" requirement. No new requirements; the requirement is unchanged, the new scenario is the hardware-acceptance test.

No other capability specs change. The asound.conf / host_vars layer is config beneath the capability surface (the spec says "the configured ALSA capture device" — which device that is, is config).

## Impact

**Code**

- [`satellite/etc/asound.conf`](../../../satellite/etc/asound.conf) — add `hw_XVF3800` / `dmix_XVF3800` / `plug_XVF3800_play` / `plug_XVF3800_cap` / `plug_XVF3800` / `plug_XVF3800_chime` aliases mirroring the existing C50 block.
- [`deploy/ansible/inventory/host_vars/radiobox-pi.yml`](../../../deploy/ansible/inventory/host_vars/radiobox-pi.yml) — six device-knob switches.
- New Ansible task (likely under `deploy/ansible/roles/radiobox-satellite/` or a sibling role) that runs `xvf_host` over USB once at provision time to set + persist the AEC baseline.
- [`openspec/specs/wake-word-loop/spec.md`](../../specs/wake-word-loop/spec.md) — additive scenario under the AEC reference requirement.

**APIs**

None changed.

**Tests**

- Pi acceptance: wake loop fires on "hey jarvis" from ~3-4 m (vs current ~1-2 m on C50). Far-field claim, no automation, manual.
- Pi acceptance: "hey jarvis stop" while Radio 4 plays at full volume → captured WAV transcribes cleanly to "hey jarvis stop", no radio bleed. This is the closing test for the preroll-radio-bleed scratch.
- Pi acceptance: all four playback sinks (canned ack, Piper TTS, resolver mpv, voice-timers chime) emit audibly through the A10. No HDMI fallback.
- Re-run the existing `unified-barge-in` Group 8.2-8.6 scenarios with the XVF3800 in place; nothing should regress.

**Out of scope**

- 48 kHz HA firmware flash (Spotify fidelity). Default 16 kHz firmware ships first as a known-good baseline; the HA-variant flash is a follow-up gated on librespot being wired on the Pi. Tracked in [`.scratch/wire-xvf3800-when-it-arrives/02-48khz-output-for-spotify.md`](../../../.scratch/wire-xvf3800-when-it-arrives/02-48khz-output-for-spotify.md).
- 6-channel raw firmware (4 mics + 2 reference). Only useful if we ever move beamforming/AEC to the host, which we don't plan to do — the on-chip processing is the point of buying the XMOS variant.
- 12-LED WS2812 ring + DoA visualisation via `xvf_host`. Free win, but separate change so this one stays an audio-path swap only.
- C50 hardware retirement (deleting the alias block from `asound.conf`, removing C50-specific Ansible tasks, decommissioning the device). Keep one release of rollback headroom, then a follow-up cleanup change.
- librespot Connect receiver on the Pi. Spotify on the kitchen Pi unlocks the 48 kHz firmware decision; it's tracked separately and is not blocking this swap.
- Re-tuning the OpenWakeWord confidence threshold for the XVF3800's different SNR profile. If far-field acceptance shows the current threshold is now too lax/strict, raise a scratch follow-up; don't pre-empt.

## Sequencing

This is a single physically-atomic cutover (the C50 unplugs and the XVF3800 plugs in). The change is small enough not to need a feature-flag rollout; rollback is "revert the host_vars commit, re-plug the C50, re-deploy". The work is sequenced inside the change itself: aliases land first, host_vars switches second, AEC tuning baked third, validation runs fourth.
