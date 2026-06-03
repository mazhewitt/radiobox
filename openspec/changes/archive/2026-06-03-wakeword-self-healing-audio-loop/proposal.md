## Why

On the unattended kitchen Pi, the wakeword service has twice frozen into a hard outage: under loud playback through the shared XVF3800, the PortAudio/ALSA capture feeder thread wedges into a 100%-CPU native spin and stops feeding frames, while the systemd unit stays `active (running)` and `/health` keeps returning HTTP 200 (its `last_check` is wall-clock, not loop-liveness). The voice surface is dead, indistinguishable from healthy, and only a manual `systemctl restart radiobox-wakeword` recovers it — on a fixed install with no operator to SSH in. Two confirmed incidents in 24h (one a 12-hour overnight outage) close the case that this is a stable bug, not a one-off.

This is the keystone of the `self-healing-unattended-operation` reliability epic and part of Phase 3 (on-VM/on-Pi container stack) hardening. It targets the Pi and UTM deployment targets; no content tier is involved (the wakeword satellite runs Tier-independent).

## What Changes

Two halves of the same fault:

- **PREVENT (root cause):** make the capture loop resilient instead of blocking forever. Bound the frame-queue read with a timeout, act on the PortAudio overflow/xrun status flag in the capture callback (instead of only logging it), and tear down / reopen the input stream to recover the device when it stalls — all without exiting the detect loop or requiring a process restart.
- **RECOVER (watchdog):** track a monotonic audio-loop liveness timestamp updated on every chunk consumed / AEC residual tick. `/health` returns **HTTP 503** with `audio_loop_alive=false` and an `audio_loop_last_tick_ms_ago` field when the loop has not ticked for longer than a freeze threshold (default 30s ≈ 3× the ~10s AEC residual heartbeat); healthy stays HTTP 200 with `audio_loop_alive=true`. Wire a podman healthcheck (`HealthCmd=curl -fsS http://127.0.0.1:8081/health`) plus restart-on-unhealthy into the wakeword Quadlet unit so the container self-restarts after ≥2 consecutive failing probes.

This is the first instance of a healthcheck-plus-restart pattern that the follow-up `service-healthcheck-auto-restart-all-containers` change will generalise across the stack; the wakeword Quadlet edit is kept clean enough to serve as that template.

## Capabilities

### New Capabilities
<!-- none — this extends existing wakeword behavior -->

### Modified Capabilities
- `wake-word-loop`: the continuous capture requirement gains a stall-recovery behavior (reopen the capture stream on a stalled/xrun device); the runtime-health-indicators requirement gains an audio-loop liveness signal that flips `/health` to HTTP 503 when the loop stalls (a deliberate carve-out from the existing "always 200 when running" rule); and a new requirement specifies that the wakeword container restarts automatically on a sustained-unhealthy `/health`.

## Impact

- **Code:** `satellite/src/wakeword.py` — capture loop (`alsa_frames` bounded read, `_callback` status handling, `sd.InputStream` reopen ~L398–411), audio-loop liveness timestamp, and `get_health_snapshot` / health handler 503 path (~L1662–1772).
- **Deployment:** `deploy/ansible/roles/quadlet_install/templates/radiobox-wakeword.container.j2` — `HealthCmd` / `HealthOnFailure` + restart-storm guard.
- **Tests:** new failing test reproducing the capture stall (TDD); `/health` 503-on-stall test; existing wake-detection tests unchanged. `make test-from-scratch-deployment` is required because a Quadlet template changes.
- **Open decision (resolved in design):** whether the on-Pi podman version honours `HealthOnFailure=kill` so systemd restarts the unit; fallback is a sidecar systemd timer that probes `/health` and restarts on 503.
- **Downstream:** `device-health` checker already reads the wakeword `/health` nested object; a 503 response must be handled gracefully there (no behavior regression).
