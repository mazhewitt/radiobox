## Purpose

The `radiobox-audio-tee` daemon fans the satellite's single `plug_tee` ALSA sink out to two USB audio devices at their native rates — the Apple USB-C dongle (48 kHz speaker) and the ReSpeaker XVF3800 (AEC far-end reference) — with a stereo-to-mono downmix, per-output adaptive drift correction, per-output failure isolation, and AEC reference timing alignment. (Used by the `tee-16k`/`tee-48k` profiles; the `direct-48k` profile bypasses it — see the `xvf-audio-profile` capability.)
## Requirements
### Requirement: Shared playback sink for the satellite audio stack

The Pi satellite SHALL expose a single ALSA playback sink named `plug_tee` that accepts concurrent writes from multiple processes and presents itself as a normal stereo PCM. Callers SHALL be able to submit any rate, format, and channel layout supported by ALSA's `plug` PCM type; the sink SHALL convert to an internal canonical format of S16_LE / 48 kHz / 2-channel before fan-out. From a caller's perspective `plug_tee` SHALL behave identically to the legacy `plug_XVF3800` sink — any process able to write to `plug_XVF3800` SHALL be able to write to `plug_tee` without code changes.

#### Scenario: Multiple writers open plug_tee concurrently

- **WHEN** two `aplay -D plug_tee /tmp/sine.wav` processes are started simultaneously on the Pi
- **THEN** both processes exit 0 without ALSA "device or resource busy" or "broken configuration" errors
- **AND** journald structured logs from `radiobox-audio-tee.service` show the loopback capture side received samples from both writer sessions

#### Scenario: Caller may submit any rate, format, channels

- **WHEN** a caller opens `plug_tee` with rate/format/channels other than 48 kHz / S16_LE / 2 (e.g. piper TTS at 22050 Hz / S16_LE / mono, or librespot at 44100 Hz / S16_LE / stereo)
- **THEN** the open succeeds
- **AND** the audio reaches the daemon's reader thread in S16_LE / 48 kHz / 2-channel form via ALSA's plug-layer conversion

### Requirement: Fan-out to dongle and XVF3800 with mono downmix and per-branch rate conversion

The `radiobox-audio-tee` daemon SHALL deliver every sample frame received from `plug_tee` to both physical outputs simultaneously, as dual-mono after an internal stereo-to-mono downmix. The XVF reference-branch output rate SHALL be selected by the active `xvf_audio_profile` (see the `xvf-audio-profile` capability). Specifically:

- The daemon SHALL downmix incoming stereo loopback samples to a single mono channel using the formula `mono = (L + R) / 2 × 0.7071` (−3 dB headroom to avoid clipping when L and R are correlated). The downmix SHALL occur in the daemon's reader thread before frames are enqueued to either output worker.
- The daemon SHALL write the resulting mono signal to the Apple USB-C dongle (`hw:CARD=Dongle`, 48 kHz S16_LE) as **dual-mono stereo** — the same mono sample on both L and R channels — at the dongle's native rate without resampling.
- The daemon SHALL write the same mono signal to the ReSpeaker XVF3800 (`hw:CARD=Array`, S16_LE) as **dual-mono stereo**, with the L channel serving as the chip's AEC far-end reference (per XVF3800 firmware spec — see "Mono downmix preserves AEC reference correctness"). The XVF branch's rate behaviour SHALL depend on the active profile:
  - In the `tee-16k` profile (16 kHz XVF firmware), the XVF branch SHALL resample from 48 kHz to 16 kHz using an anti-aliased polyphase FIR.
  - In the `tee-48k` profile (48 kHz XVF firmware), the XVF branch SHALL deliver the canonical 48 kHz signal with **no 48k→16k downsample stage**, providing a full-band (24 kHz-bandwidth) AEC reference. (A near-identity 48 kHz→48 kHz drift resampler is retained for D6 clock-drift correction, exactly as the dongle worker does — the XVF remains a separate clock domain from the snd-aloop reader; "without resampling" here means specifically "without the 48k→16k rate conversion", not "without any resampler". See design §D5.) The XVF worker SHALL select this pass-through mode via a `RADIOBOX_AUDIO_TEE_*` environment variable rendered from the profile, without a separate daemon binary.
  - In the `direct-48k` profile the daemon is not part of the playback path at all (`audio_tee_enabled=false`); playback routes directly to the XVF3800 onboard DAC via `plug_XVF3800` and the chip supplies its own internal AEC reference, so this requirement's fan-out does not apply.
- Sample frames written to one output SHALL correspond to the same input frames written to the other, modulo any resampler transform on the XVF branch (none in `tee-48k`) and the calibrated per-output `delay_ms` ring buffers (see "AEC reference timing alignment").

#### Scenario: Same mono content reaches both outputs

- **WHEN** a known 5-second sine sweep is played through `plug_tee` as stereo content (tee daemon active — `tee-16k` or `tee-48k`)
- **THEN** the XVF3800's playback endpoint reports `RUNNING` for the full 5-second window (`cat /proc/asound/Array/pcm0p/sub0/status` shows non-idle state throughout)
- **AND** the dongle's playback endpoint similarly reports `RUNNING` for the full window
- **AND** the audible output through the A10 contains the full sweep at 48 kHz fidelity, as a mono signal (both stereo channels of the dongle carry the downmix result)

#### Scenario: XVF3800 left channel serves as the chip's AEC reference during playback

- **WHEN** the daemon is running and music is playing through `plug_tee`
- **THEN** `xvf_host` reports `AEC_FAR_EXTGAIN` as non-zero
- **AND** the chip's internal AEC subtracts the played mono signal from the mic feed (verifiable by capturing the mic stream during loud playback and confirming the played content is attenuated relative to a no-AEC baseline)
- **AND** the captured AEC reference (read via the chip's `AUDIO_MGR_OP_*` mux) matches the daemon's mono output (cross-correlates with the daemon's mono stream at >0.95 normalized correlation within the calibrated delay window)

#### Scenario: tee-48k delivers a full-band AEC reference

- **WHEN** the `tee-48k` profile is active (48 kHz XVF firmware) and music with strong content above 8 kHz is played through `plug_tee`
- **THEN** the XVF branch writes to `hw:CARD=Array` at a 48000 rate (verifiable via `/proc/asound/Array/stream0` showing a 48000 playback rate) with no 48k→16k resample stage in the XVF worker
- **AND** the chip's AEC reference contains the content above 8 kHz that the 16 kHz downsampled reference would have removed (the daemon's 48 kHz XVF output cross-correlates with the dongle's full-band output at >0.95 across the full audible band)

#### Scenario: Stereo input is downmixed before fan-out

- **WHEN** a stereo source is written to `plug_tee` containing only left-channel content (R=0)
- **THEN** the captured XVF3800 AEC reference channel (via the chip's output mux) contains the left-channel signal attenuated by ~9 dB (the −3 dB downmix headroom from the 1/√2 factor, plus −6 dB from the (L+R)/2 average where R=0 halves L — combined: L/2 × 0.7071 ≈ 0.354·L)
- **AND** both channels of the dongle output carry the same mono signal (verifiable by capturing the dongle's analog output)

### Requirement: Mono downmix preserves AEC reference correctness

The XVF3800's on-chip AEC uses only the left channel of its USB input as the far-end reference (XMOS firmware spec). The daemon SHALL therefore downmix all app playback to a single mono channel before writing to either physical output, and SHALL write the same mono signal to both outputs (as dual-mono on the dongle and as dual-mono on the XVF3800). Stereo fan-out — where dongle L = music L and dongle R = music R — SHALL NOT be implemented because it would feed the chip only half the signal the mic acoustically hears, breaking AEC for any content that differs between channels (right-only instruments, stereo widening, reverb, inter-channel phase).

#### Scenario: Daemon writes identical mono signal to both outputs

- **WHEN** the daemon is running
- **AND** the operator captures the dongle's analog output and the XVF3800's internal AEC reference (via output mux) for a 5-second known-content window
- **THEN** the captured XVF reference channel and the captured dongle L channel (acoustic, level-normalised) cross-correlate at >0.95 normalized correlation
- **AND** the captured dongle L channel and the captured dongle R channel cross-correlate at >0.99 normalized correlation (they carry identical content)

#### Scenario: True-stereo content is not preserved through plug_tee

- **WHEN** a stereo source with distinct L and R content (e.g. a Lissajous test signal, L = 1 kHz sine, R = 1.5 kHz sine) is written to `plug_tee`
- **THEN** the dongle's analog output contains the sum of both signals on both channels (the downmix), not the distinct L and R signals on separate channels
- **AND** the documented behaviour matches operator expectation per the design's mono-downmix decision (D13)

### Requirement: Per-output failure isolation

A failure on one daemon output SHALL NOT cause the other output's playback to stop. The daemon SHALL detect `-ENODEV` (and equivalent disconnect signals) on each output independently, log the event to journald at error level, and retry opening the failed output every 5 seconds without interrupting the surviving output's stream. When a failed output recovers, the daemon SHALL resume normal operation on that output without restarting itself or the surviving output.

#### Scenario: Dongle USB disconnection does not stop XVF reference writes

- **WHEN** music is playing through `plug_tee`
- **AND** the operator physically disconnects the Apple dongle USB cable
- **THEN** within 1 control-loop window the daemon logs `output=dongle event=enodev` to journald at error level
- **AND** the XVF3800's playback endpoint continues to report `RUNNING` without interruption
- **AND** the wake-word detector continues to fire on captured utterances during the disconnect

#### Scenario: XVF3800 USB disconnection does not stop dongle writes

- **WHEN** music is playing through `plug_tee`
- **AND** the XVF3800 USB enumeration is lost (kernel `usb-disconnect` event)
- **THEN** within 1 control-loop window the daemon logs `output=xvf event=enodev` to journald at error level
- **AND** music remains audible through the A10 without interruption
- **AND** when the XVF3800 re-enumerates within 60 s, the daemon resumes writes to it without restarting

#### Scenario: Daemon recovers automatically when a failed output returns

- **WHEN** an output has been failed (`-ENODEV` state) and the device returns
- **THEN** within 5 seconds the corresponding worker re-opens it
- **AND** journald logs `output=<name> event=reopen_success`
- **AND** that output begins receiving samples again without operator intervention

### Requirement: Per-output adaptive drift correction

Each daemon output worker SHALL run an independent control loop that keeps its output queue depth bounded near a configured target (default 4 periods at the worker's output rate, ~85 ms at 48 kHz) by nudging its per-output resampler ratio in response to its own queue-depth drift against the loopback reader's effective rate. The controller SHALL apply a dead zone of ±CONTROL_DEAD_ZONE_PERIODS (default 1 period) around the target: when queued depth is within the dead zone, no ratio nudge is applied, allowing the ratio to settle at its clock-matching value without accumulating overcorrection. Outside the dead zone, the controller nudges ratio in the direction that returns queued toward target. Adjustment magnitude SHALL be capped to prevent transient stalls from pushing the resampler to extreme ratios. Default values committed at Phase 3 task 4.4: per-tick nudge ±0.005 % (50 ppm), cumulative cap ±2 % from nominal, dead zone ±1 period. All controller knobs (interval, step, cap, target depth, buffer size, dead zone) SHALL be overridable per-process via `RADIOBOX_AUDIO_TEE_*` environment variables so tuning can iterate without rebuilding the image. On any xrun, the affected worker SHALL flush its output accumulator and hard-reset the resampler's internal FIR state at the **current** ratio (preserving the controller's clock-matching estimate); the other worker SHALL be unaffected.

#### Scenario: Queue depth stays bounded over a 2-hour soak

- **WHEN** the daemon runs for 2 hours with continuous 48 kHz stereo playback through `plug_tee`
- **THEN** for each output, the journald-recorded p95 queue depth stays within ±2 periods of the configured target depth
- **AND** zero drop-oldest events fire on either output queue under healthy device conditions

#### Scenario: Resampler ratio tracks each output's clock independently

- **WHEN** the daemon has been running for at least 5 minutes at steady state
- **THEN** the journald-logged `resampler_ratio_dongle` and `resampler_ratio_xvf` values are each within their configured ±cap (default ±2 %)
- **AND** the two ratios are not identical — each tracks its own hardware clock against the loopback reader

#### Scenario: xrun on one output does not affect the other

- **WHEN** the dongle output produces an xrun
- **THEN** the dongle worker's resampler ratio is preserved (not reset to nominal) and its output accumulator is flushed
- **AND** journald logs `event="xrun"` with `worker="dongle"`
- **AND** the XVF worker's resampler ratio and queue state are unaffected

### Requirement: AEC reference timing alignment via configurable per-output delay

The daemon SHALL accept a per-output `delay_ms` configuration parameter (default 0) and apply it as a fixed-length ring buffer between the output worker's queue dequeue and the resampler input. The XVF branch's `delay_ms` SHALL be settable to a calibrated value such that the chip's AEC reference samples arrive aligned with the corresponding acoustic signal at the mic, within the chip's adaptive AEC delay tracker window. The fixed delay buffer SHALL be decoupled from the queue-depth control loop — drift correction adjusts resampler ratios; the delay buffer length stays fixed.

Calibration of `xvf_delay_ms` SHALL use the XVF3800's **internal output mux** (`AUDIO_MGR_OP_*` configurable channels exposed via `xvf_host`) to capture the chip-internal AEC reference signal and the chip-internal mic signal simultaneously. The calibrated delay SHALL be the value that produces a causally-valid peak in the cross-correlation between captured reference and captured mic — measured inside the chip, not via external PCM-to-mic. External-only calibration would assume zero chip-internal pipeline latency, which is not true.

#### Scenario: delay_ms is configurable via container environment

- **WHEN** the operator sets `RADIOBOX_AUDIO_TEE_XVF_DELAY_MS=70` in the `radiobox-audio-tee.container` environment
- **AND** the container restarts
- **THEN** the XVF worker's startup log line in journald includes the configured delay value
- **AND** the XVF write timing lags the dongle write timing for the same input sample by approximately 70 ms (verifiable via daemon-emitted per-period timestamps)

#### Scenario: Calibration uses the chip's internal mux feedback

- **WHEN** the operator runs the Phase 4 calibration procedure
- **THEN** the procedure routes the XVF3800's internal AEC reference channel to a captureable position via `xvf_host` `AUDIO_MGR_OP_*` mux configuration
- **AND** the captured AEC reference signal during a known test burst matches the daemon's mono output (cross-correlation peak > 0.95)
- **AND** the captured AEC-reference-to-mic peak lag identifies the value committed as `RADIOBOX_AUDIO_TEE_XVF_DELAY_MS`

#### Scenario: Calibrated delay holds during 2-hour soak

- **WHEN** the daemon runs with a calibrated `xvf_delay_ms` value for 2 hours
- **THEN** the chip's AEC continues to cancel the played audio from the mic feed at the chip's measured baseline efficacy (verifiable via mic capture during loud playback)
- **AND** wake-word capture during playback meets the false-reject and false-accept rate bounds captured in `wire-xvf3800-mic` task 5.4 (no regression vs the single-path 16 kHz baseline)
- **AND** the AEC-reference-to-mic causal delay measured at the start and end of the 2-hour run differ by less than 30 ms (drift in the calibrated alignment is bounded)

### Requirement: Stable dongle ALSA card identity via udev

The Apple USB-C → 3.5 mm Headphone Jack Adapter (USB VID:PID `05ac:110a`) SHALL appear in `/proc/asound/cards` with the short-id `Dongle` across reboots, USB rescans, and physical replug events. This SHALL be enforced via a udev rule deployed by the Ansible role at `/etc/udev/rules.d/85-radiobox-dongle.rules` that matches `ATTRS{idVendor}=="05ac"` and `ATTRS{idProduct}=="110a"`, setting `ATTR{id}="Dongle"`. The satellite `asound.conf` `hw_dongle` PCM alias SHALL reference `hw:CARD=Dongle`, not the kernel-auto-assigned single-letter id.

#### Scenario: Card id persists across reboot

- **WHEN** the Pi is rebooted with the Apple dongle plugged in
- **THEN** `cat /proc/asound/cards` lists a card with short-id `Dongle` for vendor:product `05ac:110a`

#### Scenario: Card id persists across replug

- **WHEN** the Apple dongle is physically unplugged and replugged while the Pi is running
- **THEN** the re-enumerated card retains the short-id `Dongle`
- **AND** `aplay -L | grep -c hw:CARD=Dongle` returns at least 1

#### Scenario: Asound.conf references the stable id, not the auto-assigned id

- **WHEN** `make deploy-pi` completes
- **THEN** `satellite/etc/asound.conf` (and its synced copies in `tts/etc/asound.conf`, `resolver/etc/asound.conf`) contains `card "Dongle"` in the `hw_dongle` PCM definition
- **AND** no PCM definition references `card "A"` or any other auto-assigned single-letter id

### Requirement: All plug_tee writer containers share the host IPC namespace

Every container that opens `plug_tee` SHALL run with `--ipc=host` (Quadlet `IPCNamespace=host`) so that dmix's SysV shared memory segment (keyed by `ipc_key 47114713`) is reachable from a single shared kernel namespace. A container deployed with a private IPC namespace would silently create its own dmix instance and contend with the others on `hw:Loopback,0,0`, defeating the concurrency guarantee. The deploy verification step SHALL enforce this and SHALL fail with a clear error if any writer container is misconfigured.

#### Scenario: All writer containers run with host IPC after deploy

- **WHEN** `make verify-pi` runs after a successful `make deploy-pi`
- **THEN** for each of `radiobox-satellite`, `radiobox-piper`, `radiobox-orchestrator`, `radiobox-librespot`, and `radiobox-audio-tee`, `podman inspect <container> | jq -r '.[0].HostConfig.IpcMode'` returns `host`
- **AND** the verify step exits 0

#### Scenario: Misconfigured writer container fails verify-pi

- **WHEN** a plug_tee writer container is deployed with a non-host IPC namespace
- **THEN** `make verify-pi` exits non-zero with a clear error message naming the misconfigured container and the offending IPCMode value
- **AND** the deploy is treated as failed

### Requirement: Audio-tee daemon ordered before plug_tee writers

The `radiobox-audio-tee.service` SHALL be ordered (via systemd `After=`/`Wants=` directives) to reach `active` only after the kernel `snd-aloop` module is loaded and the USB sound cards have enumerated. Every plug_tee writer service (`radiobox-satellite`, `radiobox-piper`, `radiobox-orchestrator`, `radiobox-librespot`) SHALL declare `After=radiobox-audio-tee.service` so that writers cannot open `plug_tee` before the daemon is consuming the aloop capture side. Writers attempting to open `plug_tee` before the daemon is ready would cause the loopback buffer to fill with no drain and immediately xrun.

#### Scenario: Daemon active before any writer at boot

- **WHEN** the Pi boots
- **THEN** the systemd journal timeline shows `radiobox-audio-tee.service` reaching `active (running)` before any of `radiobox-satellite`, `radiobox-piper`, `radiobox-orchestrator`, `radiobox-librespot` reach `active (running)`
- **AND** the writer services' journald logs during their startup window do not contain ALSA "broken pipe", "underrun", or "no configurations available" errors

#### Scenario: Writer service restart waits for daemon

- **WHEN** the audio-tee service is stopped (`systemctl stop radiobox-audio-tee.service`)
- **AND** any writer service is restarted (`systemctl restart radiobox-piper.service`)
- **THEN** the writer service either remains in `activating` state until audio-tee is restarted to `active`, OR starts with a clear "audio-tee unavailable, writes will buffer" warning in its journald log without crashing

### Requirement: Structured observability for daemon health

The radiobox-audio-tee daemon SHALL emit structured journald log entries (one per control-loop window, ~1 s cadence) containing at minimum the following fields: `xrun_count_dongle`, `xrun_count_xvf`, `queue_depth_dongle`, `queue_depth_xvf`, `resampler_ratio_dongle`, `resampler_ratio_xvf`, `reopen_events_dongle`, `reopen_events_xvf`, `period_us_dongle`, `period_us_xvf`. In addition to the periodic snapshot, the daemon SHALL emit a discrete error-level log line at the moment of: any xrun, any reopen attempt (success or failure), and any resampler-ratio cap saturation lasting more than 10 control-loop windows.

#### Scenario: Structured periodic snapshot parses as JSON

- **WHEN** the daemon has been running for at least 60 seconds
- **AND** the operator runs `journalctl -u radiobox-audio-tee.service --output=json --since "60 sec ago" | jq -r 'select(.MESSAGE != null) | .MESSAGE' | head -1`
- **THEN** the returned line parses as JSON
- **AND** the parsed JSON contains all the fields listed above

#### Scenario: Discrete xrun log line

- **WHEN** an xrun occurs on any output
- **THEN** journald contains an error-level log line within 1 second carrying structured fields including `event="xrun"`, `output="dongle"` or `"xvf"`, and a timestamp

#### Scenario: Resampler cap saturation surfaces as a discrete warning

- **WHEN** an output's resampler ratio remains at its ±0.5 % cap for more than 10 control-loop windows continuously
- **THEN** journald contains a warning-level log line with `event="resampler_cap_saturated"` and the output name
- **AND** the daemon does not silently degrade further without logging

### Requirement: Single-path rollback preserved

The previous single-path playback aliases (`plug_XVF3800`, `plug_C50`, and their helpers) SHALL remain defined in `satellite/etc/asound.conf` after the cutover, fully functional as a rollback path. Reverting from `plug_tee` to `plug_XVF3800` SHALL be possible by editing the five Pi host_var playback knobs and redeploying, without rebuilding any container images. A stopped `radiobox-audio-tee.service` SHALL NOT block the rollback path: with the daemon stopped, `plug_XVF3800` writers SHALL function exactly as they did before this change shipped.

#### Scenario: plug_XVF3800 remains usable after cutover

- **WHEN** the deploy has cut over to `plug_tee` and the audio-tee service is stopped
- **AND** the XVF3800's 3.5 mm jack is reconnected to the A10 Aux In (manual hardware revert)
- **AND** the operator runs `aplay -D plug_XVF3800 /tmp/sine.wav` directly on the Pi
- **THEN** audio is audible through the A10
- **AND** no host-side ALSA reconfiguration was required to make the alias work

#### Scenario: Full rollback restores single-path operation

- **WHEN** the operator reverts the five Pi host_vars playback knobs from `plug_tee` back to `plug_XVF3800` (chime back to `plug_XVF3800_chime`) and reruns `make deploy-pi`
- **AND** physically replugs the XVF3800 3.5 mm jack into the A10
- **THEN** within 60 seconds of the deploy completing, all five writer services are emitting audio through the XVF3800 single-path stack as they did before this change
- **AND** `make verify-pi` reports green for the single-path configuration

