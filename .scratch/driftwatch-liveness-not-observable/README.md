# Driftwatch reports healthy while not watching, and nothing can tell

Status: ready-for-agent
Reported: 2026-08-01
Reporter: mazda (promoted out of [[librespot-connect-session-drift]] deferred residuals)
Epic: [[self-healing-unattended-operation]]

## Problem

`radiobox-librespot-driftwatch.service` has exactly one liveness signal —
systemd's `ActiveState=active` — and that signal has now been wrong three
times, for three unrelated reasons, without ever once going amber.

The unit is a long-running bash pipeline (`journalctl -f | awk | while read`).
Every way it can stop working leaves the main process alive and the unit
`active (running)`:

1. **Stale matcher (found 2026-07-31).** The script is long-running, so a
   deploy that rewrote it changed the file on disk while the host kept
   executing the old `awk` program. Signature B shipped 07-28 and was still
   not running on 07-31. Unit `active` throughout. *Fixed* — `notify: restart
   driftwatch` on the env_rendering tasks.
2. **Matcher never executes (found 2026-08-01).** `awk` is mawk, which does
   not run the program until its input buffer fills (>128KB measured; the
   stream carries ~0.9 bytes/sec). awk was alive, reading one 27-byte tick per
   30s, and running none of it. Unit `active` throughout, `NRestarts=0`, and
   the process argv contained the correct current matcher. *Fixed* — mawk gets
   `-W interactive`.
3. **Matcher death hangs the script (known, still open).** The script's
   `exit 1` path covers `journalctl` dying, but not the *matcher* dying while
   the journal is idle: bash waits on the whole pipeline, so the unit sits
   `active (running)` with nothing watching, indefinitely. Never observed in
   the field — but neither was #2 until it caused an outage.

The first two were each found only by hand, during a user-reported outage,
after the failure they were supposed to prevent had already happened.

## Why this matters

This is the same failure mode as the bug the watcher exists to fix. librespot
drifts off the Connect session while staying `active (running)`, so systemd
cannot see it — that is the entire reason this watcher was built. The watcher
then inherited the identical property one level up, and nothing watches the
watcher.

It is also *worse* than the original bug, because it is silent in both
directions: a broken watcher looks exactly like a healthy one that has had
nothing to do. Signature C fires perhaps once a day; "no restarts logged" is
the expected steady state, so absence of output is not evidence of anything.

`verify-pi` cannot close this. It asserts `ActiveState=active`, which every
one of the three failures above passed — including the three-day-old stale
process in #1.

## Proposed shape

Two halves, and the first makes the second possible.

1. **Make the watcher assert its own liveness.** `Type=notify` +
   `WatchdogSec` on the unit, with the restart loop calling
   `systemd-notify WATCHDOG=1` on each tick it actually processes. Ticks
   already arrive on a known cadence (`DRIFTWATCH_TICK_SECS`, default 30s),
   so the heartbeat is free — and crucially it is emitted from **inside the
   matcher's output path**, so it proves the awk program is running, not just
   that the process exists. That covers #2 and #3 with one mechanism, and
   would have caught both.

   `WatchdogSec` wants headroom over the tick cadence (a few missed ticks, not
   one) so a busy Pi doesn't cause a restart loop. Note the interaction with
   the *inherited* `StartLimit*` guard — see below.

2. **Give `verify-pi` something real to assert.** Once the watchdog exists,
   the deploy gate can check the unit's `WatchdogTimestamp` is recent rather
   than merely that it is active. Cheaper interim check, if the watchdog turns
   out to be a bigger job: compare `ActiveEnterTimestamp` against the script's
   mtime, which catches #1 directly.

### Open questions

- `systemd-notify` from a non-main process needs `NotifyAccess=all`; confirm
  the heartbeat can come from the `while read` subshell, or restructure so the
  main shell emits it.
- Does a `Type=notify` unit interact badly with the `ExecStart` being a bare
  script? May need `NotifyAccess=all` plus an explicit `READY=1` after the
  first tick.

## Relationship to other work

- [[librespot-connect-session-drift]] — parent. These two items were deferred
  residuals in its 2026-07-31 critic review; the 2026-08-01 entry there is the
  evidence for #2. That issue stays open on its own terms (a natural drift
  caught end-to-end) and should NOT be blocked on this one.
- [[self-healing-unattended-operation]] — parent epic. This is the
  "who watches the watcher" gap in it.

## Triage note

`ready-for-agent`: the mechanism is well specified and the test surface now
exists — `DriftwatchLiveStreamTests` in
`deploy/_lib/tests/test_librespot_driftwatch.py` runs the whole live path
under `journalctl`/`systemctl` PATH shims, so a killed-matcher case can be
driven there without touching the Pi. Verification on the Pi is still wanted
before calling it done, because the watchdog interacts with real systemd.

Carries a companion residual worth folding in while the unit file is open:
the driftwatch unit sets no explicit `StartLimitIntervalSec`/`StartLimitBurst`
and so inherits systemd's defaults, measured live on the Pi as `10s`/`5`. With
`RestartSec=10s` the restarts are at least 10s apart, so five can never land
inside a 10s window and the inherited guard can never fire. Adding a watchdog
adds a new restart path into exactly that gap.
`deploy/_lib/tests/test_gluetun_restart_backoff.py` is a ready-made pattern
for pinning it (`86484c55` fixed the identical class of bug on gluetun).
