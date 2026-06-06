# StartLimitIntervalSec is in [Service] across all radiobox Quadlets — silently ignored

Status: resolved (2026-06-06) → openspec/changes/deploy-reliability-and-wake-gap-quick-wins (deployed to Pi; from-scratch + live verify assertions pass)
Reported: 2026-06-05
Reporter: claude (found during gluetun-self-heal-recreate validation, task 4.2)

## What

Every radiobox Quadlet that carries a restart-storm guard declares it in the
unit's `[Service]` section:

```
[Service]
...
StartLimitIntervalSec=300s
StartLimitBurst=10
```

But systemd only reads `StartLimitIntervalSec` from the **`[Unit]`** section.
Placed under `[Service]` it is silently ignored and the effective value falls
back to `DefaultStartLimitIntervalSec` (10s). Confirmed on UTM:

```
$ systemctl show radiobox-resolver -p StartLimitBurst -p StartLimitIntervalUSec
StartLimitIntervalUSec=10s      # NOT 300s
StartLimitBurst=10
```

`StartLimitBurst` happens to still take effect from `[Service]` (legacy compat),
so the misplacement is invisible unless you check the interval specifically.

## Why it matters

With effective interval 10s, burst 10, and `RestartSec=5s`, a unit restarts at
most ~2× per 10s window — it can never reach 10 restarts in 10s. So the guard
**never settles a fast-crashing container to `failed`; it loops forever.** The
"settles to failed instead of thrashing" guarantee from the self-healing epic
(`generalise-container-healthchecks`) is currently inoperative on every unit.

## Affected units (first-party — gluetun already fixed)

`radiobox-resolver`, `radiobox-orchestrator`, `radiobox-piper`,
`radiobox-wakeword` (and any other unit with `StartLimit*` in `[Service]`:
`radiobox-bbc-chromium`, `radiobox-whatsapp`, `radiobox-audio-tee`,
`radiobox-librespot`). Both copies each — `deploy/satellite/quadlets/*.container`
and `deploy/ansible/roles/quadlet_install/templates/*.container.j2`.

`radiobox-gluetun` was fixed in change `gluetun-self-heal-recreate` (moved to
`[Unit]`, re-verified `StartLimitIntervalUSec=5min`) — use it as the template.

## Fix

Move `StartLimitIntervalSec=` / `StartLimitBurst=` from `[Service]` to `[Unit]`
in each quadlet (both source-of-truth and j2). Verify with
`systemctl show <unit> -p StartLimitIntervalUSec` → `5min`. Gate with
`make test-from-scratch-deployment` (touches Quadlet units).

## Verification idea (bundle these regression guards here)

Add assertions to the verification role / `verify.sh` (deferred from
`gluetun-self-heal-recreate` critic #2 to avoid a third from-scratch cycle there):

1. For each self-healed unit, `systemctl show -p StartLimitIntervalUSec` must
   equal the intended value (300000000 µs), so a future `[Service]` regression
   fails the deploy.
2. `grep -q '^HEALTH_RESTART_VPN=off$' /etc/radiobox/gluetun.env` — guards the
   gluetun-self-heal property that gluetun's internal 7s VPN-restart loop stays
   disabled (a template/merge regression would silently re-enable the flap).
