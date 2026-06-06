# Change: deploy-reliability-and-wake-gap-quick-wins

> Created: 2026-06-05
> Status: draft

## Why

Two independently-small, already-triaged (`ready-for-agent`) fixes are bundled
here: a deploy-reliability correctness fix that needs the
`make test-from-scratch-deployment` gate, and a zero-risk observability addition
that rides along on the same review.

> A third fix — XVF3800 PCM-level persistence across USB re-enumeration — was
> originally bundled here but **deferred** after hardware testing on the kitchen
> Pi (2026-06-06) showed the spec'd udev rule (and even the stock
> `90-alsa-restore.rules`) cannot win: the XVF3800 firmware re-asserts its ~37
> default at the *tail end* of enumeration, after every synchronous restorer has
> run. It needs a delayed/retried apply and is tracked back in
> `.scratch/xvf3800-pcm-resets-on-usb-enum/` with the full findings.

1. **Restart-storm guard silently inoperative.** Every first-party Quadlet
   declares `StartLimitIntervalSec`/`StartLimitBurst` in `[Service]`. systemd
   reads `StartLimitIntervalSec` only from `[Unit]`; in `[Service]` it is
   silently ignored and falls back to `DefaultStartLimitIntervalSec` (10s). With
   effective interval 10s, burst 10, `RestartSec=5s`, a unit restarts at most
   ~2×/10s and can never reach 10 restarts in the window — so the "settles to
   `failed` instead of thrashing" guarantee from `container-self-healing` is
   currently **inoperative on every unit**. (`radiobox-gluetun` was already
   fixed in `gluetun-self-heal-recreate`; it is the template.)
   Source: `.scratch/startlimit-misplaced-in-service-section/`.

2. **Wake-to-command gap is unmeasured.** There is no number for the interval
   between the wake-word detect event and the first speech chunk in the live
   capture. It is the prerequisite for every late-fire / wake-model tuning
   decision; without it we are guessing whether late-fire is the bottleneck.
   Source: `.scratch/wake-late-fire-instrument-gap/`.

## What Changes

- **Move the restart-storm guard knobs to `[Unit]`** in every first-party
  Quadlet that carries them. Five units have both copies and must be edited in
  each — source-of-truth `deploy/satellite/quadlets/<unit>.container` AND the
  `quadlet_install` `<unit>.container.j2` template: `radiobox-resolver`,
  `radiobox-orchestrator`, `radiobox-piper`, `radiobox-wakeword`,
  `radiobox-bbc-chromium`. Three units are **j2-only** (no source-of-truth
  `.container`): `radiobox-audio-tee`, `radiobox-librespot`,
  `radiobox-whatsapp`. Mirror the already-fixed `radiobox-gluetun`. Add
  deploy-time verification asserting the effective `StartLimitIntervalUSec`
  equals the intended value (and `StartLimitBurst` = 10), so a future
  `[Service]` regression fails the deploy. Fold in the deferred
  `gluetun-self-heal-recreate` regression guard (`HEALTH_RESTART_VPN=off` in
  `/etc/radiobox/gluetun.env`).

- **Emit `wake_to_command_gap_ms`** (integer ms) on the satellite `wake.capture`
  and `wake.capture_after_boop` spans: the gap between the OpenWakeWord detect
  event and the first VAD chunk that exceeded threshold in the live capture.
  Absent (not 0, not -1) when no speech was captured. Zero behaviour change.

## Capabilities

### Modified Capabilities
- `container-self-healing`: adds a requirement that the restart-storm guard knobs
  are declared in `[Unit]` so the existing "settles to failed" guarantee is
  actually effective, plus a deploy-time placement assertion.
- `latency-observability`: extends the "Satellite stages" requirement so the
  `wake.capture` span carries `wake_to_command_gap_ms`.

## Impact

- Affected specs: `container-self-healing`, `latency-observability`
- Affected code:
  - `deploy/satellite/quadlets/*.container` and
    `deploy/ansible/roles/quadlet_install/templates/*.container.j2` (StartLimit move)
  - `deploy/ansible/roles/verification/tasks/main.yml` (StartLimit + burst +
    gluetun-flag assertions)
  - `satellite/src/wakeword.py` (`vad_endpointed_capture` + `run_loop` span attr)
- Deployment gate: fix 1 changes `deploy/ansible/**` + Quadlet units, so this
  change requires `make test-from-scratch-deployment` (a disposable Lima
  bootstrap + `verify.yml` run — **not** `deploy-utm`/`test-all`); that gate
  exercises the StartLimit/burst assertions. Fix 2 is offline-testable
  (`make test-local` + the satellite pytest suite) and rides the same review.

## Out of scope

- Any change to wake-model behaviour, thresholds, or dispatch paths (the gap is
  measurement only; the tuning decision lives in
  `.scratch/openwakeword-late-fire-tuning/`).
- XVF3800 PCM-level persistence across USB re-enumeration — deferred to
  `.scratch/xvf3800-pcm-resets-on-usb-enum/` (see the note under **Why**).
