# Wakeword: detect audio-loop freeze in /health for auto-restart

Status: ready-for-agent
Epic: [[self-healing-unattended-operation]] (keystone — recover-from-freeze half; pairs with [[wakeword-capture-thread-wedges-under-load]] which prevents it)
Triage resolution (2026-06-01): the open Quadlet question below is answered — **no** `.container` template currently uses `HealthCmd`/`HealthOnFailure` anywhere on Pi or UTM (verified across all 9 templates in `deploy/ansible/roles/quadlet_install/templates/`). Establishing that pattern here is net-new infra, generalised in [[service-healthcheck-auto-restart-all-containers]]. Confirm the on-Pi podman version supports `HealthOnFailure=kill` during the design step; fall back to a sidecar timer if not.

## Symptom

The wakeword satellite's audio capture/detection thread can wedge while the HTTP server thread stays responsive. `systemctl` sees the unit as `active`, `/health` returns `running: true` with a fresh `last_check`, but no wakes fire and no AEC heartbeats are logged. Only a manual `systemctl restart radiobox-wakeword` recovers.

### Observed incident — 2026-05-27 (Pi, kitchen)

- 19:58:29 — last successful wake ("try edm on spotify"), routed cleanly to Spotify.
- 20:01:11 — last `aec.residual` heartbeat in the wakeword container log.
- 20:01 → 20:08 — no further wakeword log output. Container alive at 68 % CPU (7 min 43 s consumed in ~10 min wall clock — hot loop).
- During the freeze, `/health` still served `running: true, last_check: 2026-05-27T18:07:32Z` and `capture_device_visible: true`. Indistinguishable from healthy.
- Manual `systemctl restart radiobox-wakeword` succeeded only after `SIGKILL` (exit 137 — the wedged process ignored SIGTERM).
- Suspected trigger: an XVF3800 capture/playback hiccup at ~20:01 that audio-tee recovered (`reopen_events_xvf: 1`, accompanied by ~500 xruns on the xvf worker shortly after). The wakeword loop's `sounddevice` / PortAudio read against `plug_XVF3800` likely got stuck and never returned.

### Observed incident — 2026-05-28 (Pi, kitchen) — repro #2

Second occurrence within ~24 h, on the same container instance restarted at 20:08 the previous night. Ran healthy for ~1 h 12 m, then froze at **21:20:13** (2026-05-27) and stayed wedged overnight until the user noticed wake wasn't responding at ~09:30 the next morning.

Sharpened trigger hypothesis — the freeze correlates with a **Piper TTS playback event going through audio-tee**:

- 21:17:02 — spurious wake fired (ASR transcript "at 19 years old, you can see the image of the world's most famous artist" — likely TV background); routed to spotify skill.
- 21:17:10 — spotify skill returned `unknown_entity`; orchestrator emitted `orch.tts.error` and Piper rendered a 4.5 s error message through ALSA (`tts.attempted: true, audio_out: alsa, duration_ms: 4475, success: true`).
- 21:17:13 — first elevated `aec.residual` in wakeword logs (-15.9 dB; previously stable around -50 dB).
- 21:20:13 — last wakeword log line. Audio loop wedged.
- By 21:24, audio-tee shows `reopen_events_xvf: 2` (was 1 after yesterday's incident) and `xrun_count_xvf: 1057` — second XVF playback reopen on the audio-tee side, and the wakeword's `plug_XVF3800` capture read didn't survive it.

State at 09:32 the next morning (12 hours into the freeze):

- `/health` happily returning `running: true, last_check: 2026-05-28T07:32:01Z` — indistinguishable from healthy.
- Container CPU pegged: **12 h 20 m of CPU consumed in ~13 h wall clock ≈ 95 % avg** — confirms a hot loop with no useful work.
- `systemctl is-active` returned `active`. systemd had no signal to recycle.

The repeatability (twice in <24 h on the same machine, both triggered around audio-tee XVF playback events) closes the case that this is a stable bug, not a one-off. The watchdog is the right intervention regardless of whether the underlying XVF/PortAudio hang is also fixed later.

## Why this matters

A frozen wakeword is indistinguishable from a working one over HTTP, so neither systemd nor a future watchdog has a signal to act on. The Pi is a fixed kitchen install — users won't SSH in to recycle the unit. The container needs to self-report degraded so podman / systemd can recycle it without human intervention.

## Proposed fix

Three small pieces, all in the wakeword satellite + its Quadlet unit:

1. **Track audio-loop liveness.** In the capture/detect loop in [satellite/src/wakeword.py](../../satellite/src/wakeword.py), write a monotonic timestamp (`last_audio_loop_ns`) on every chunk consumed from `plug_XVF3800` (or at least on every AEC residual tick). One atomic write per loop iteration; no locking needed.
2. **Surface in `/health`.** When `now - last_audio_loop_ns > FREEZE_THRESHOLD_MS` (default 30000 — 3× the current ~10 s AEC heartbeat cadence), `/health` returns **HTTP 503** with `audio_loop_alive: false` and a new `audio_loop_last_tick_ms_ago` field. Healthy state stays HTTP 200 with `audio_loop_alive: true`.
3. **Wire the Quadlet healthcheck.** Add a podman healthcheck to the wakeword `.container` template (likely under `deploy/ansible/roles/radiobox-wakeword/templates/`) — `HealthCmd=curl -fsS http://127.0.0.1:8081/health`, plus `HealthOnFailure=kill` (or equivalent restart-on-unhealthy) so systemd restarts the unit when `/health` flips for ≥ 2 consecutive probes.

## Acceptance

- `/health` returns 503 within ~30 s of the audio loop ceasing to log. Reproducer: pause the audio loop thread (`kill -STOP` on the worker subprocess, or a unit test that stalls the loop fixture) and assert the endpoint flips to 503 with `audio_loop_alive: false`.
- Healthy state returns 200 with `audio_loop_alive: true` and a small `audio_loop_last_tick_ms_ago` value.
- Quadlet healthcheck restarts the container automatically when `/health` is 503 for ≥ 2 consecutive probes. Verify by inducing the freeze on UTM and observing `systemctl status radiobox-wakeword` log a restart.
- No change to wake-detection behavior in the healthy path (existing tests still pass).

## Out of scope

- Diagnosing the root cause of the underlying XVF3800-driven freeze (the underlying bug is separate from the self-healing mechanism — this issue makes recovery automatic, it does not prevent the freeze).
- Adding equivalent healthchecks for orchestrator / audio-tee / piper. Same pattern can be replicated later; this issue stays wakeword-scoped.

## Triage notes (needs-triage)

Open question before promotion: does Quadlet on the current Pi `podman` version support `HealthCmd` + `HealthOnFailure=kill` such that the systemd unit restarts on unhealthy? If yes, step 3 is a 5-line template edit. If not, fall back to a sidecar systemd timer that probes `/health` and `systemctl restart`s on 503. Confirm before marking `ready-for-agent`.

## Related

- [../wakeword-high-volume-aec/](../wakeword-high-volume-aec/) — AEC behavior under load; today's freeze coincided with audio-tee xvf reopen + xrun storm.
- [../xvf3800-pcm-baseline-survives-replug-and-reboot/](../xvf3800-pcm-baseline-survives-replug-and-reboot/) — XVF resilience adjacent.
