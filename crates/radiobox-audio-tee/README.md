# radiobox-audio-tee daemon

A dedicated Rust daemon that bridges the XVF3800 mic array and Apple USB-C audio dongle over a single ALSA sink (`plug_tee`). Solves the concurrent-writer + rate-mismatch problem that pure ALSA cannot express: multiple services write playback audio concurrently to a shared sink, which must simultaneously fan out to two USB audio devices at different rates (16 kHz for the XVF3800's AEC reference, 48 kHz for the dongle's acoustic playback).

## Architecture

See **[design.md](../../openspec/changes/add-audio-tee-forwarder/design.md) § D5** for the full design.

```
Reader thread (hw:Loopback,1,0 @ 48 kHz S16_LE stereo)
  ├─ Downmix stereo → mono
  └─ Enqueue mono frames to both workers via bounded crossbeam channels

Dongle worker (hw:CARD=Dongle @ 48 kHz)          XVF worker (hw:CARD=Array @ 16 kHz)
  ├─ Dequeue mono frames                           ├─ Dequeue mono frames
  ├─ Adaptive resample 48k → 48k (drift correction)├─ Resample 48k → 16k (rubato)
  ├─ Fixed delay buffer (default 0 ms)             ├─ Fixed delay buffer (calibrated ~70 ms)
  ├─ Promote mono → dual-mono stereo               ├─ Promote mono → dual-mono stereo
  ├─ ALSA write to dongle                          ├─ ALSA write to XVF3800
  └─ Error isolation: xrun recovery + reopen       └─ Error isolation: xrun recovery + reopen
     on -ENODEV (max 60 attempts / ~5 min)            on -ENODEV (max 60 attempts / ~5 min)
```

## Environment variables

### AEC alignment

- **`RADIOBOX_AUDIO_TEE_XVF_DELAY_MS`** (default: calibrated value, e.g. `70`)  
  Fixed delay in milliseconds inserted on the XVF3800 reference branch to align the chip's AEC algorithm with the acoustic path latency (dongle + A10 buffer + speaker delay). Calibrated via `deploy/scripts/xvf_aec_calibrate.sh` (task 5.3). See design.md § D12.

- **`RADIOBOX_AUDIO_TEE_DONGLE_DELAY_MS`** (default: `0`)  
  Fixed delay on the dongle (audible playback) branch. Normally zero; the dongle is the timing reference.

### D6 drift-correction controller tunables

All six controller knobs are overridable via environment variables so on-Pi tuning does not require a container rebuild. Defaults committed after Phase 3 calibration (task 4.4):

- **`RADIOBOX_AUDIO_TEE_CONTROL_INTERVAL_PERIODS`** (default: `50`)  
  Controller tick spacing in reader periods (~1 second at 48 kHz / 1024-frame periods).

- **`RADIOBOX_AUDIO_TEE_CONTROL_STEP`** (default: `0.00005` = 50 ppm)  
  Per-tick resampler ratio nudge magnitude, as a relative fraction of the nominal target ratio. ±50 ppm per tick responds to clock drift without chattering.

- **`RADIOBOX_AUDIO_TEE_CONTROL_RATIO_CAP_RELATIVE`** (default: `0.02` = ±2%)  
  Cumulative drift cap from nominal ratio. Prevents unbounded runaway if real drift exceeds the correction budget.

- **`RADIOBOX_AUDIO_TEE_QUEUE_DEPTH_TARGET_PERIODS`** (default: `4`)  
  Controller setpoint in periods (~85 ms at 48 kHz). Per-output queue-depth is controlled to stay within ±1 period of this target.

- **`RADIOBOX_AUDIO_TEE_BUFFER_PERIODS`** (default: `8`)  
  Explicit ALSA playback buffer size in periods per device. Pinned so the controller can derive queued = buffer_size − avail reliably.

- **`RADIOBOX_AUDIO_TEE_CONTROL_DEAD_ZONE_PERIODS`** (default: `1`)  
  Dead zone around target depth. Controller skips ratio nudges when queued is within ±dead_zone_periods of target, preventing P-controller oscillation.

## Failure semantics

Per **design.md § D7** — error isolation ensures a single device failure does not cascade:

| Failure | Daemon behaviour |
|---|---|
| Daemon crash | systemd `Restart=on-failure` (5 s backoff); brief audio gap on resume. |
| Dongle USB drop (-ENODEV) | Worker retries open every 5 s (max 60 attempts / ~5 min). XVF writer unaffected; AEC reference continues. |
| XVF USB drop (-ENODEV) | Worker retries open every 5 s. Audible playback continues; AEC degraded until device returns. |
| Both devices gone | Both workers in retry loop; reader continues but queues fill and drop oldest frames. |
| xrun (-EPIPE) | Worker flushes output accumulator, resets resampler state at current ratio, resumes. Sibling unaffected. |
| Short write or stall ≥5s | Treated as effective -ENODEV; worker closes, reopens. |

## Structured logging via journald

Emit tracing-journald events in two categories:

### Per-control-window: `event="control_window"` (every ~1 second)

Fires once per N periods (default N=50) with combined metrics from both output workers. Query example:

```bash
journalctl -u radiobox-audio-tee.service --output=json --since "5 min ago" \
  | jq 'select(.event=="control_window") | {
    period_count,
    queue_depth_dongle,
    queue_depth_xvf,
    resampler_ratio_dongle,
    resampler_ratio_xvf,
    xrun_count_dongle,
    xrun_count_xvf,
    drops_dongle,
    drops_xvf,
    period_us_dongle,
    period_us_xvf,
    reopen_events_dongle,
    reopen_events_xvf
  }'
```

### Discrete error events: level=error

- **`event="xrun"`** — xrun (-EPIPE) on one worker, recovered with accumulator flush.  
  Fields: `worker` (dongle|xvf), `xrun_count` (monotonic), `flushed_samples`.

- **`event="reopen_attempt"`** — device lost (-ENODEV), entering reopen retry loop.  
  Fields: `worker`, `reopen_count` (monotonic), `errno`.

- **`event="reopen_success"`** — device successfully reopened after one or more attempts.  
  Fields: `worker`, `reopen_count`, `attempts_until_success`.

- **`event="resampler_cap_saturated"`** — controller has pegged at ±ratio_cap for ≥10 consecutive ticks.  
  Indicates real drift exceeds the correction budget. Fields: `worker`, `consecutive_ticks`, `cap_relative`.

## Calibration and deployment

**AEC alignment calibration:**  
See `deploy/scripts/xvf_aec_calibrate.sh` — drives the XVF3800's configurable output mux to expose internal AEC signals for cross-correlation measurement against captured microphone feed.

```bash
# On the Pi, with the daemon running:
sudo ./deploy/scripts/xvf_aec_calibrate.sh mux-ref     # Switch mux to expose AEC ref (L) + raw mic (R)
./deploy/scripts/xvf_aec_calibrate.sh gen-tone         # Generate test WAVs
# Play via: aplay -D plug_tee /tmp/cal_burst_50ms.wav
# Capture via: ./deploy/scripts/xvf_aec_calibrate.sh capture 5
# Cross-correlate the recorded AEC reference against recorded mic feed
# Commit measured peak lag as RADIOBOX_AUDIO_TEE_XVF_DELAY_MS in the Quadlet
sudo ./deploy/scripts/xvf_aec_calibrate.sh mux-restore # Restore production mux
```

**Quadlet template:**  
`deploy/ansible/roles/quadlet_install/templates/radiobox-audio-tee.container.j2` builds the daemon via `image_delivery` and deploys with `--device=/dev/snd --ipc=host` (D8).
