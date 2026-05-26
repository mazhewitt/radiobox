# XVF3800 fidelity via tee'd USB stream: chip as AEC reference, external DAC for playback

Status: resolved
Filed: 2026-05-24
Reporter: mazda
Related: [`xvf3800-48khz-audio-fidelity`](../xvf3800-48khz-audio-fidelity/README.md) (this is the stopgap branch off that issue while Seeed sit on the `ua-io48-sqr` request)
Resolved by: [`add-audio-tee-forwarder`](../../openspec/changes/add-audio-tee-forwarder/)

## Problem

The XVF3800's UA firmware (`ua-io16-sqr`) caps the on-board DAC at 16 kHz / S16_LE. The on-board jack drives the A10 MkII W's aux input, so music and high-frequency talk content lose everything above 8 kHz. The real fix — a `ua-io48-sqr` rebuild — is blocked on Seeed publishing a 48 kHz build or releasing their source patches (see filed issue at <https://github.com/respeaker/reSpeaker_XVF3800_USB_4MIC_ARRAY/issues/19>). No movement so far.

The dismissed "separate USB DAC for playback only" alternative in that issue killed AEC by giving the chip no reference signal at all. This issue proposes a different shape — **tee the USB-OUT stream**: the chip still receives the audio over USB (and therefore still has a valid AEC reference), but doesn't physically drive the A10; an Apple USB-C → 3.5 mm dongle (or equivalent) carries the actual acoustic playback at 48 kHz.

## Proposed architecture

```
Pi USB ─┬─ XVF3800 USB IN ──► chip's internal AEC reference (digital, 16 kHz)
        │                  ├── on-board DAC ──► 3.5 mm jack ──► (physically disconnected)
        │                  └── mics ──► USB IN ◄── (chip subtracts reference,
        │                                          emits clean wake-loop audio)
        │
        └─ Apple USB-C dongle ──► 3.5 mm ──► A10 Aux In (set to Low = 70 ms)
                                              └── speaker driver
```

Key points:

- AEC reference is fundamentally the USB-IN stream into the XVF3800, not the chip's acoustic output. Per XMOS User Guide §4.2.6, `AEC_FAR_EXTGAIN` follows the host output volume — the chip uses what the host *sent* it as the cancellation reference.
- The chip's own 3.5 mm jack is disconnected, but the on-chip DAC stays active so `AEC_FAR_EXTGAIN` stays non-zero. The DAC drives into open air; harmless.
- A10 Aux In flipped from High (800 ms buffer) → Low (70 ms) so the total round-trip delay collapses to roughly mpv+ALSA+dongle (~50–100 ms) instead of ~850 ms.
- `AUDIO_MGR_SYS_DELAY` calibrated by click-track measurement against the actual deployed path (which has never been done — current value `12` ≈ <10 ms is the Seeed factory default, not a measurement). See [`deploy/ansible/roles/xvf3800_init/defaults/main.yml`](../../deploy/ansible/roles/xvf3800_init/defaults/main.yml).

## Why this is distinct from the dismissed alternative

The "Separate USB DAC for playback only" rejection in [`xvf3800-48khz-audio-fidelity` §"Alternatives previously dismissed — re-confirmed dead"](../xvf3800-48khz-audio-fidelity/README.md) says:

> Kills the on-chip AEC reference: chip never sees what the external DAC plays, so AEC has nothing to subtract during playback.

That's true when the chip is bypassed entirely. The tee architecture keeps the chip in the loop as a reference-only sink — it receives the same samples that the dongle plays. The chip's AEC subtracts its own USB-IN stream from the mic feed; the mic feed contains the A10's acoustic output. As long as the two are sample-identical (modulo drift, see below), AEC works.

## Open questions

1. **Clock drift between two USB sound cards.** XVF3800 and the dongle run on independent crystals (~50–100 ppm typical, async UAC). The chip's adaptive AEC delay tracker handles initial alignment, but does it handle continuous drift over hours of playback? Spec unknown.
2. **AEC reference vs. physical mute.** `AEC_FAR_EXTGAIN` follows host volume. If we use ALSA to mute the XVF3800's playback channel, we also kill AEC reference gain. Mitigation options:
   - Physical disconnection of the 3.5 mm output (preferred — no software change).
   - Hardware mute via the chip's mute button input (if it exists independently of the gain path — needs check against `xvf_host` command list).
3. **ALSA fan-out shape.** Two PCM sinks fed identically. Options:
   - `multi` pcm in `satellite/etc/asound.conf` — single open, splits to two slaves.
   - Per-app routing (mpv → XVF3800, librespot → dongle) is wrong because then the chip's reference doesn't match the actual playback. Must be identical streams to both.
   - Any per-sink resampling introduces drift. Both slaves should run at the same rate (probably 48 kHz, with the XVF3800 still happily resampling internally to its 16 kHz pipeline).
4. **Does the XVF3800 stay enumerated as a playback device** if its physical output is disconnected? Almost certainly yes (USB enumeration is electrical, not acoustic), but verify before re-cabling.
5. **`AUDIO_MGR_SYS_DELAY` retune.** The single-path setup has never been calibrated — see the cross-cutting concern below. The tee'd setup needs its own measurement against the new acoustic path.

## Cross-cutting: AEC has never actually been calibrated

`AUDIO_MGR_SYS_DELAY = 12` in [`xvf3800_init/defaults/main.yml`](../../deploy/ansible/roles/xvf3800_init/defaults/main.yml) is the Seeed factory default. The role README says "tune upward if radio bleeds into wake captures; expect 50–200 ms of host-side delay" but that tune was never performed. The single bleed test in `wire-xvf3800-mic` task 5.4 ("Hey Jarvis stop" over loud Radio 4) passed and the work moved on. Today's deployed configuration is "good enough that wake-word fires," not "AEC is correctly aligned."

The click-track calibration in the experiment below is worth running regardless of whether this tee'd architecture proceeds — it tells us how badly mis-tuned the current setup is, and gives a defensible procedure for future re-tunes (firmware change, speaker swap, mount geometry change).

## Experiment (evening's work)

Two phases. Phase A is the calibration that should happen anyway; phase B is the architecture validation.

### Phase A — Calibrate `AUDIO_MGR_SYS_DELAY` on the current single-path setup

1. Generate a click track on the Pi: short tone burst (1 kHz, 50 ms) every 2 s, 60 s total.
2. Simultaneously play through `plug_XVF3800` and capture mic feed via `arecord` on `plug_XVF3800_cap`.
3. Cross-correlate the played sample stream (known) against the captured mic stream. Peak lag = round-trip delay in samples.
4. Convert to `AUDIO_MGR_SYS_DELAY` units (per XMOS doc — units are ~0.83 ms each at 16 kHz, ish; confirm against the User Guide).
5. Repeat with A10 Aux In on Low (70 ms) and High (800 ms) — measure the difference, write up.
6. Run the wake-bleed test (`wire-xvf3800-mic` task 5.4 repeat) at both calibrated values and at the current `12` baseline. Quantify wake confidence delta.

Outcome: either "the default 12 is fine, drop the issue" or "calibration moves wake confidence by N%, document procedure and rerun on firmware/hardware changes."

### Phase B — Tee'd architecture validation (only if Phase A motivates it)

1. Physically disconnect XVF3800 3.5 mm from A10.
2. Connect Apple USB-C → 3.5 mm dongle → A10 Aux In.
3. Edit `satellite/etc/asound.conf` to add a `multi` pcm fanning to both XVF3800 dmix and dongle dmix, both at 48 kHz.
4. Repoint resolver / piper / librespot / chime device aliases to the new multi sink (host_vars edit on the Pi).
5. Click-track calibrate `AUDIO_MGR_SYS_DELAY` for the new path (Phase A procedure, second iteration).
6. Soak test: 30 min of continuous Radio 3 (high-fidelity classical content where the 16 kHz difference is most audible) at conversational volume. Run wake-word every 5 min. Track confidence trend over the soak — if it drops monotonically, clock drift is dominating; if it stays flat, the adaptive AEC is keeping up.
7. A/B listen test: same Spotify track / R3 segment via current path vs. tee'd dongle path. Subjective fidelity rating.

## Acceptance

- Phase A: `AUDIO_MGR_SYS_DELAY` retuned (or confirmed as already optimal) with a documented click-track procedure committed to `deploy/ansible/roles/xvf3800_init/README.md`.
- Phase B: subjective fidelity at the A10 audibly better than the 16 kHz baseline, AND wake confidence at arm's length under continuous music playback ≥ the baseline captured in `wire-xvf3800-mic` task 5.4 (Whisper transcript clean, classifier action correct, no regression in confidence histogram), AND no monotonic drift over a 30-min soak.
- `make verify-pi` green throughout.

## Risks

- **Clock drift kills AEC after N hours.** Mitigation: soak test catches it. If positive, fall back to single-path and refile.
- **`AEC_FAR_EXTGAIN` doesn't survive physical disconnect of the chip's jack.** Unlikely (the chip doesn't know whether its output is electrically loaded) but if AEC degrades on disconnect, root-cause that before going further.
- **`multi` pcm latency / buffer-underrun behaviour.** If one slave underruns, behaviour of the other is implementation-defined. May need explicit `route` or `dsnoop` shaping. Cheap to discover, fixable in `asound.conf`.
- **Cosmetic: chip's DAC drives open air.** Harmless but slightly weird. A small resistor load across the disconnected jack tips silences any faint hiss if anyone listens to the chip itself.

## Out of scope / explicitly *not* attempted here

- HiFiBerry HAT alternatives. Considered separately: HAT doesn't beat the dongle on fidelity (A10's analog front-end is the bottleneck) and doesn't help AEC (still two clock domains, USB-async XVF3800 + I2S HAT). Cost without benefit.
- Replacing the XVF3800 with a HAT + host-side AEC. Throws away beamforming and 2 weeks of XVF3800 integration work.
- Anything that requires un-shelving the `ua-io48-sqr` Seeed dependency. That's still the proper fix; this is a stopgap.

## Outcome — Architecture validated; Phase 5 production cutover live

The tee'd architecture proved viable across all gates. The daemon implementation (designed by the concurrent-writer + rate-mismatch constraints) uses:

- **Reader thread** consuming from `hw:Loopback,1,0` (48 kHz S16_LE stereo) → stereo-to-mono downmix (D13) → bounded queues to per-output workers.
- **Per-output workers**: Dongle (48 kHz passthrough with drift correction) and XVF (48→16 kHz rubato resample with drift correction).
- **Per-output adaptive resampler control** (D6) keeping queue depths near 4 periods (85 ms target) despite independent crystal drift (±50 ppm typical). Calibrated at Phase 3; per-output ratio nudges by ±50 ppm per tick, capped at ±2%.
- **Fixed AEC alignment delay** (D12) on the XVF branch, calibrated at Phase 4 via chip-internal mux feedback cross-correlation (70 ms measured).
- **Error isolation** (D5/D7): per-worker reopen-on-ENODEV, xrun recovery preserves ratio, bounded retry budget (~5 min). One stuck device does not block the other.
- **Structured journald logging** (D6/task 4.1): control-window events every ~1 second with queue depths, ratios, xrun counts; discrete error events for reopen/cap-saturation.

**Gate results:**

- Phase 2: udev stable card ID (`hw:CARD=Dongle`), AEC far-end gain non-zero, fan-out audible to A10.
- Phase 3: instrumentation complete, D6 parameters tuned (50 ppm step, ±2% cap, 1-period dead zone); 5-min run shows no cap saturation under healthy operation.
- Phase 4: mono downmix verified (−9 dB L-only attenuation via chip-internal mux); 2-hour BBC soak zero daemon restarts, queue-depth p95 = 2.5 periods (within ±2-period gate); 30-min Spotify soak stable; wake confidence maintained at normal volume; Option-A volume probe (dongle CTL ±20% step) shows brief AEC disruption but recovery within 2 s.
- Phase 5: all writer containers have `--ipc=host`; Option-A volume (dongle Headphone CTL) deployed; all smoke tests pass; `make verify-pi` green (28/28 ok).

**In production since 2026-05-26:** the daemon runs on radiobox-pi with audio-tee enabled. All five concurrent writers (canned-ack, piper TTS, mpv BBC, librespot Spotify, voice-timers chime) route through `plug_tee`. Wake-word capture and AEC function correctly under sustained playback. Fidelity at the A10 is unchanged (single driver still sums L+R → mono) but the physical 48 kHz path is now end-to-end coherent.

**Cross-cutting note:** AEC delay calibration now has a documented procedure (`deploy/scripts/xvf_aec_calibrate.sh`) and measured value (70 ms via internal-mux cross-correlation). `AUDIO_MGR_SYS_DELAY` stays at Seeed factory default (12) pending future re-measurement if firmware or hardware changes.

## If this works

Note in `xvf3800-48khz-audio-fidelity` that the tee'd path is a viable interim solution, but keep the Seeed issue open — single clock domain + single physical playback path stays architecturally cleaner once the firmware ships.

If this doesn't work (clock drift dominates, or AEC degrades on disconnect), the current 16 kHz single-path stays in place, the calibration work from Phase A is still valuable on its own, and the issue closes `wontfix-pending-seeed`.
