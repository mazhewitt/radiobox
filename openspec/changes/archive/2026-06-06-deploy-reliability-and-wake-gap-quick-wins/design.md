# Design: deploy-reliability-and-wake-gap-quick-wins

## Why these two together

> **Deferral note (2026-06-06):** a third fix — XVF3800 PCM-level persistence
> across USB re-enumeration — was originally bundled here. Hardware testing on
> the kitchen Pi during apply showed the spec'd udev rule cannot work: the
> XVF3800 firmware re-asserts its ~37 default at the *tail end* of enumeration,
> after both the udev `add` rule and the stock `90-alsa-restore.rules`
> (`alsactl restore`) have run. Once settled the value is stable, so the fix
> needs a *delayed/retried* apply (e.g. `systemd-run --no-block` from the udev
> add running an `amixer cset` retry loop). That is a materially different design
> than the one-line rule specified, so the fix was split back out to
> `.scratch/xvf3800-pcm-resets-on-usb-enum/` with the full findings. This change
> now carries only fixes 1 and 2 below.

Fix 1 changes `deploy/ansible/**` + Quadlet units, which is exactly the trigger
for `make test-from-scratch-deployment` (per the Makefile docstring: "Run when
deploy/ansible/**, bootstrap_lima_vm.py, or Quadlet units change"). That gate is
a disposable Lima instance running `bootstrap.yml` + `verify.yml` and tearing
down — **not** `deploy-utm`/`test-all`. It is the expensive step. Fix 2 (the
wake-gap observability addition) is offline-testable and rides the same review.

This is a deliberate, narrow bundle of `ready-for-agent` issues — not a theme
epic. Each fix is independently revertible.

## Fix 1 — StartLimit placement

systemd reads `StartLimitIntervalSec` only from `[Unit]`. `StartLimitBurst`
happens to still take effect from `[Service]` (legacy compat), which is why the
misplacement was invisible: burst looked set, but the interval silently fell back
to `DefaultStartLimitIntervalSec` (10s).

Mechanical move, mirroring the already-fixed `radiobox-gluetun`: relocate both
`StartLimitIntervalSec=300s` and `StartLimitBurst=10` from `[Service]` to
`[Unit]`. Five guarded units have **two** copies (source-of-truth
`deploy/satellite/quadlets/<unit>.container` + `quadlet_install`
`<unit>.container.j2`): resolver, orchestrator, piper, wakeword, bbc-chromium.
Three are **j2-only** (no `.container` source-of-truth): audio-tee, librespot,
whatsapp — edit only the template for those. (gluetun is already fixed.)

The deploy-time `StartLimitIntervalUSec` assertion (below) goes in the
`verification` Ansible role (`roles/verification/tasks/main.yml`), not the
ad-hoc `verify.sh`. `systemctl show` reads the static unit file, so it returns
the configured value even for units that aren't `active` — the assertion holds
on Lima where some services may not have started.

Verification (regression guards, deferred here from `gluetun-self-heal-recreate`
critic #2 to avoid a third from-scratch cycle there):

- For each guarded unit, `systemctl show <unit> -p StartLimitIntervalUSec` must
  equal `300000000` (5min) — a future `[Service]` regression then fails the deploy.
  (`--value` may render either `300000000` or `5min` depending on systemd
  version; both are accepted, the 10s fallback is not.)
- For each guarded unit, `systemctl show <unit> -p StartLimitBurst` must equal
  `10`. Burst still takes effect from `[Service]` (legacy compat), so the
  interval check alone wouldn't catch a burst regression — asserted per the spec
  scenario ("AND StartLimitBurst reports 10").
- `grep -q '^HEALTH_RESTART_VPN=off$' /etc/radiobox/gluetun.env` — guards that
  gluetun's internal 7s VPN-restart loop stays disabled (a template/merge
  regression would silently re-enable the flap).

## Deferred — XVF3800 PCM persistence (hardware findings)

Split to `.scratch/xvf3800-pcm-resets-on-usb-enum/`. Recorded here so the design
record is intact: on the kitchen Pi the XVF3800 re-asserts its UAC default (numid
5 → ~37, numid 6 unaffected → 60, hence an L/R-asymmetric reset) at the **tail
end** of USB enumeration. Both a udev `add` rule (with `sleep 1`) and the stock
`90-alsa-restore.rules` (`alsactl restore` from `/var/lib/alsa/asound.state`) run
*before* that final firmware reset and are clobbered. Confirmed empirically:
`alsactl restore Array` and a manual `amixer cset` both stick when the device is
settled, and a settled value is stable for ≥8 s — so a delayed apply wins. The
robust design is a decoupled, retried apply fired from the udev add
(`systemd-run --no-block` running an `amixer cset numid=5/6` retry loop over
~10 s); this also avoids blocking the udev worker. Deferred because it is a
materially larger change than the one-line rule originally specified.

## Fix 2 — wake-to-command gap

`wake_to_command_gap_ms = (first_speech_ns - wake_detect_ns) // 1_000_000`, where
`first_speech_ns` is the monotonic_ns of the first VAD chunk with `prob >= threshold`
inside `vad_endpointed_capture`. `wake_detect_ns` is already threaded through.
Thread `first_speech_ns` back from `vad_endpointed_capture` (extend the returned
tuple) and set the attribute in `run_loop`.

The attribute is **absent** (not 0, not -1) when no speech was captured, so
"no command" is distinguishable from "command at t=0". One unit test against a
fixture where speech starts at a known offset confirms the computed value.

Spec scope is the `wake.capture` span. Wiring the value through to the
orchestrator activations buffer for later querying is optional and left to apply
(see `.scratch/wake-late-fire-instrument-gap/` scope item 3); it is not required
by the acceptance here.
