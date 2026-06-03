## Context

The wakeword satellite (`satellite/src/wakeword.py`, Python + OpenWakeWord, deployed as the `radiobox-wakeword` container on the Pi and UTM) runs a continuous ALSA capture loop and a loopback `/health` server. Today there are two independent gaps that combine into a silent outage:

1. **No capture-stall recovery.** The capture path is a `sd.InputStream` (PortAudio/ALSA) feeding a queue; the detect loop blocks on `q.get()` (`wakeword.py:411`). The `_callback` (`wakeword.py:371`) receives an overflow/`status` flag but only logs it. When the shared XVF3800 faults under loud playback (`audio-tee` logs `reopen_events_xvf`, xrun storms), the feeder thread spins at 100% CPU in native code and never calls `_callback` again — the stream is never torn down or reopened, so the wedge is permanent until the process dies.

2. **No audio-loop liveness in `/health`.** `get_health_snapshot` (`wakeword.py:1662`) sets `last_check` from `time.strftime(...)` — wall clock, always fresh. A frozen loop is reported as HTTP 200 healthy. Neither systemd (unit stays `active`) nor the `device-health` operator checker can distinguish dead from healthy.

Confirmed twice on the kitchen Pi (2026-05-27, 2026-05-28), both coincident with playback through the shared XVF3800. The Pi is a fixed kitchen install with no operator to recycle the unit.

This change is the keystone of the `self-healing-unattended-operation` epic and establishes the healthcheck+restart pattern that `service-healthcheck-auto-restart-all-containers` will generalise.

## Goals / Non-Goals

**Goals:**
- The capture loop recovers from a stalled/xrun'd device by reopening the stream, without exiting the detect loop or needing a process restart.
- `/health` flips to HTTP 503 within ~30s of the audio loop ceasing to tick, exposing `audio_loop_alive` and `audio_loop_last_tick_ms_ago`.
- The wakeword container self-restarts on sustained-unhealthy `/health`, with no human intervention.
- The Quadlet healthcheck edit is clean and generic enough to be the template the follow-up epic change reuses across services.

**Non-Goals:**
- Diagnosing/fixing the underlying XVF3800/PortAudio device fault that triggers the stall (separate, harder; this change makes the satellite *survive* it, not prevent it at the driver).
- Adding healthchecks to other services (orchestrator, resolver, piper, audio-tee, librespot) — that is the explicit follow-up change.
- Any change to wake-detection behaviour, VAD, preroll, or dispatch on the healthy path.

## Decisions

### D1 — Two independent mechanisms, both shipped together
Capture-stall recovery (prevent) and the liveness watchdog (recover) are deliberately both in scope. The recovery path inside the process should handle the common case fast; the watchdog + container restart is the backstop for the case where the in-process recovery itself fails to take (e.g. the native spin never returns control to Python to even attempt a reopen). Shipping only one leaves a known hole. They are testable independently.

### D2 — Bounded read + reopen on the capture loop
Replace the unbounded `q.get()` with `q.get(timeout=READ_TIMEOUT_S)`. On timeout, or on a set overflow/`status` flag observed in `_callback`, tear down and re-create the `sd.InputStream` (close → reopen with the same device/params) and continue the detect loop. The reopen is bounded/backed-off so a genuinely-gone device doesn't busy-loop reopening. `READ_TIMEOUT_S` is short relative to the freeze threshold (e.g. ~1–2s) so in-process recovery wins the race against the watchdog under normal faults.
- *Alternative considered — restart-only (no in-process recovery):* rely solely on the container watchdog. Rejected: slower (≥30s freeze + restart), drops the wake surface entirely each fault, and a restart is heavier than a stream reopen for what is often a transient xrun.

### D3 — Monotonic liveness timestamp, surfaced in `/health`
Add a module-level `last_audio_loop_ns = time.monotonic_ns()`, written once per detect-loop iteration on every chunk consumed (single atomic write, no lock). `get_health_snapshot` computes `audio_loop_last_tick_ms_ago = (now - last_audio_loop_ns)/1e6` and `audio_loop_alive = age_ms <= FREEZE_THRESHOLD_MS` (default 30000 ≈ 3× the ~10s AEC residual heartbeat cadence). When `audio_loop_alive` is false the health handler returns **HTTP 503** (still a well-formed JSON body); otherwise HTTP 200 as today.
- *Why 30s / 3×:* the AEC residual heartbeat already ticks ~every 10s, so the loop has multiple chances to update the timestamp within the window; 3× avoids false-positive 503s from a single slow iteration.
- *Wall-clock recovery (accurate):* the threshold is 30s, but end-to-end recovery is longer. After the loop goes silent at T=0, `/health` begins 503-ing at T≈30s; the watchdog needs `HealthRetries=2` consecutive failing probes at `HealthInterval=15s`, so the kill fires at ~T+45–60s (probe phase dependent), plus `RestartSec=5s` and a fresh `HealthStartPeriod=30s` before probes count again. Realistic freeze→resumed-listening is **~60–95s**, not 30–45s. The spec sets no wall-clock bound; this is the honest figure. The in-process reopen (D2, ~1.5s) is what keeps the *common* xrun case sub-second — the container restart is the backstop for when reopen can't take.
- *Monotonic clock* (not wall clock) so NTP steps / suspend don't spuriously trip it.

### D4 — Carve-out to the "always 200 when running" rule
The existing `wake-word-loop` spec says `/health` returns 200 "even when one or more dependencies are degraded" (orchestrator unreachable, etc.). A stalled audio loop is explicitly *not* a dependency degradation — it is the service failing its core job — so it is the one condition that returns 503. Dependency degradations (orchestrator unreachable, fixture mode, disabled) keep returning 200 exactly as before. This distinction is load-bearing: it is what lets the podman healthcheck restart on a frozen loop without restart-looping on a VPN/orchestrator blip (the same trap the resolver healthcheck must avoid in the follow-up change).

### D5 — Quadlet healthcheck mechanism: podman-native first, sidecar timer fallback
Add to `radiobox-wakeword.container.j2`:
```ini
HealthCmd=curl -fsS --connect-timeout 3 --max-time 10 http://127.0.0.1:8081/health
HealthInterval=15s
HealthRetries=2
HealthStartPeriod=30s
HealthOnFailure=kill
```
`HealthOnFailure=kill` + the unit's existing `Restart=` policy gives self-restart after ≥2 consecutive failing probes (~30s).
- *`--max-time` is load-bearing (added after UTM verification, 2026-06-03):* the probe must fail fast when the endpoint is *unresponsive*, not only when it returns non-2xx. `get_health_snapshot` calls `sd.query_devices()` (ALSA enumeration) on the health-server thread, and the fault we recover from is a wedged audio subsystem — which can hang that enumeration. A UTM induced-freeze proved that without a timeout `curl` blocks forever, `podman healthcheck run` never completes, the health timer never re-fires, and the unit stays `healthy` indefinitely — the watchdog silently defeated. `--max-time 10` (< `HealthInterval`) makes a hung/slow `/health` fail the probe deterministically. This also resolves the critic's out-of-scope concern about `sd.query_devices()` blocking the probe path. **Open question O1** must be resolved first (see below): if the on-Pi podman version does not honour `HealthOnFailure=kill` for Quadlet units, fall back to a per-service sidecar systemd `.timer` + oneshot that curls `/health` and `systemctl restart`s `radiobox-wakeword` on non-2xx. The spec states the *behaviour* (container restarts on sustained unhealthy) so either mechanism satisfies it.
- Pair with a restart-storm guard (`StartLimitIntervalSec` / `StartLimitBurst`) so a persistently-broken device backs off and surfaces as `failed` to `device-health` rather than thrashing.

### D6 — Keep the edit reusable
The healthcheck stanza and storm-guard are written so the follow-up `service-healthcheck-auto-restart-all-containers` change can lift them into the other `.container.j2` templates with only the port and (for resolver) the degraded-vs-dead distinction changed. No wakeword-specific cleverness in the Quadlet.

## Risks / Trade-offs

- **In-process reopen races the watchdog and both fire** → On a transient xrun, D2 recovers in ~1–2s; the watchdog only trips at 30s, so a successful reopen updates the timestamp and the 503 never arms. Acceptable; restart is the backstop only when reopen fails to take.
- **Restart loop on a genuinely dead device (e.g. unplugged USB)** → Mitigated by D5 storm-guard; after the burst the unit stays `failed` and `device-health` reports it for the operator, which is the correct end state (hardware needs a human anyway).
- **503 breaks the `device-health` operator checker** → The checker reads the wakeword `/health` nested object; it must treat a 503 with `audio_loop_alive=false` as `failed` (not a parse error). Covered by a task + the spec already permits `failed` classification. No new behaviour for the 200 path.
- **`HealthOnFailure=kill` unsupported on the Pi's podman** → O1; sidecar-timer fallback keeps the change shippable. Resolve before implementation, not after.
- **Liveness timestamp written from the wrong thread** → It must be updated on the thread that actually consumes frames from the queue (the detect loop), not in `_callback`; updating it in the callback would keep ticking even while the detect loop is starved. The write goes in the detect loop after a successful chunk consume.

## Migration Plan

1. Land code + tests behind existing config; no flag needed (recovery and liveness are always-on, healthy path unchanged).
2. Resolve O1 on a real Pi podman before merging the Quadlet edit.
3. `make test-from-scratch-deployment` (Quadlet template changed) + UTM verification of the induced-freeze → restart loop.
4. Rollback: revert the Quadlet stanza (removes auto-restart) and/or the liveness 503 path independently; the capture-recovery code is self-contained and low-risk to keep.

## Open Questions

- **O1 — RESOLVED (2026-06-02, yes):** The Pi runs `podman 5.4.2` / `systemd 257`. A Quadlet `-dryrun` on the Pi confirmed `HealthCmd` / `HealthInterval` / `HealthRetries` / `HealthOnFailure=kill` are all parsed and translated to `--health-cmd`, `--health-interval`, `--health-retries`, `--health-on-failure kill` on the generated `ExecStart`. Combined with the template's existing `[Service] Restart=on-failure`, `kill` on sustained-unhealthy lets systemd restart the unit. **D5 mechanism = podman-native; the sidecar-timer fallback is NOT needed** (Task 1.2 / Task 4.3 are N/A).
- **O2:** Exact `READ_TIMEOUT_S` and reopen back-off values — tune on UTM/Pi so transient xruns recover silently without log spam. Start at ~1.5s read timeout, capped exponential reopen back-off.
- **O3 (follow-up):** `get_health_snapshot` runs on the probe path and does `sd.query_devices()` (ALSA enumeration) + a 2s `requests.get` to the orchestrator `/health`. The probe is bounded by `--max-time 10`, but if `sd.query_devices()` on a *loaded* Pi (mpv + audio-tee + piper all active) regularly approaches that budget it could cause a false-positive restart. Measure the `query_devices()` upper bound under load on the Pi; if it's marginal, the follow-up `service-healthcheck-auto-restart-all-containers` change should add a lightweight liveness-only endpoint (no device enumeration / no orchestrator probe) for the healthcheck to hit instead of the full `/health`.
