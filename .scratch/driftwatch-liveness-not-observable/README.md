# Driftwatch reports healthy while not watching, and nothing can tell

Status: ready-for-human
Reported: 2026-08-01
Resolved: 2026-08-01 (shipped to prod; one soak observation outstanding)
Reporter: mazda (promoted out of [[librespot-connect-session-drift]] deferred residuals)
Epic: [[self-healing-unattended-operation]]

> **Implemented and deployed to the Pi 2026-08-01.** Both halves plus the
> `StartLimit*` residual have landed. Verified on the Fusion VM (systemd 257 +
> mawk) *and* on prod: the Pi's watcher now pings its watchdog on an exact 30s
> cadence with `NRestarts=0`, and `verify-pi` is green including both new
> checks. See [What landed](#what-landed) at the bottom.
>
> Left `ready-for-human` for one reason only: nobody has watched it for a full
> day yet, which is the evidence that `WatchdogSec=120s` is not too tight for a
> busy Pi. Archive once that soak is clean.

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

   *Measured 2026-08-01, and partly wrong as stated.* Bash does wait for every
   pipeline member (confirmed directly: with a `sleep` as the producer, killing
   the middle member leaves the script blocked forever). But the shipped
   producer notices — `journalctl -f` **exits when its reader goes away**, so a
   hard-killed matcher collapses the pipeline and the existing `exit 1` fires
   within a second. So #3 as written self-heals today. What does *not* is the
   neighbouring case this framing missed: a matcher that is **alive and simply
   not executing**. That is #2 exactly, it produces no stream end for anything
   to detect, and it is the one that caused the outage. The fix below covers
   the whole class rather than the death case.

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

### Open questions — both answered on the Fusion VM (systemd 257 + mawk)

- ~~`systemd-notify` from a non-main process needs `NotifyAccess=all`; confirm
  the heartbeat can come from the `while read` subshell~~ — **yes.** With
  `NotifyAccess=all` the ping lands from the pipeline subshell via a
  short-lived `systemd-notify` child, and `WatchdogTimestamp` advances on every
  one. No restructuring needed. (systemd ≥ 253 validates the sender by pidfd,
  so the old short-lived-sender race does not apply.)
- ~~Does a `Type=notify` unit interact badly with the `ExecStart` being a bare
  script?~~ — **no.** `READY=1` rides the first processed tick. The script now
  emits its first tick immediately instead of after one `TICK_SECS`, so
  `systemctl start` returns in ~40 ms rather than blocking a whole tick period
  on every deploy.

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

## What landed

Implemented 2026-08-01. `make test-all` green (local + Fusion VM e2e).

**1. The watcher asserts its own liveness.** The awk program prints
`ALIVE <ts>` on every tick it processes; the restart loop turns each one into
`systemd-notify WATCHDOG=1`, with `READY=1` on the first. Because the beat
originates *inside the awk program*, it cannot be produced by a process that is
merely alive — which is the exact distinction #2 turned on. Unit gains
`Type=notify`, `NotifyAccess=all`, `WatchdogSec=120s` (4x the 30s tick).
`--check` now filters the matcher's stdout to `FIRE` lines so heartbeats do not
read as detections.

**2. `verify-pi` has two things a broken watcher cannot fake.** A
`WatchdogTimestamp` no older than 150s (retried, since the deploy has just
restarted the unit) proves the matcher is *executing*; `ActiveEnterTimestamp`
against the script/env mtimes proves it is the *deployed* matcher, which the
watchdog alone cannot — a stale process pings just as happily. That second
check is what would have caught #1.

**3. `StartLimit*` residual.** Now explicit: `StartLimitIntervalSec=0` in
`[Unit]`, with `RestartSteps=5` / `RestartMaxDelaySec=300s` doing the
throttling. Off rather than widened, because a start limit here latches
`failed` and needs a human `systemctl reset-failed` before anything watches
librespot again — strictly worse than the storm. Same trade as
`radiobox-gluetun` (`86484c55`). Pinned by `DriftwatchUnitPolicyTests`, which
reuses the gluetun test's section-aware parser so `StartLimit*` cannot drift
into `[Service]` where systemd ignores it.

### Verified on the Fusion VM (systemd 257 + mawk — same as the Pi)

Ran the real script under the real unit template, then:

| Scenario | Result |
| --- | --- |
| Normal running, 5 min | `NRestarts=0`, ping every 30s — no false positive |
| `systemctl start` with `Type=notify` | returns in **36 ms** (immediate first tick) |
| Matcher **SIGSTOP**ped (alive, not executing — i.e. #2) | `Watchdog timeout (limit 2min)!` 120s after the last beat → restart → healthy 10s later |
| Matcher **SIGKILL**ed (#3) | script exits within 1s on its own (`journalctl -f` drops out) → restart in 10s |
| Script rewritten without a restart (#1) | verify check 2 reports "started 100s BEFORE its script was written" |
| Both verify-pi checks against a healthy unit | pass |

### Verified on the Pi (prod, 2026-08-01)

Deployed with `make update-pi` from a clean jj workspace off `main`
(`ok=196 changed=40 failed=0`), then `make verify-pi` (`ok=51 failed=0`).

- Unit came up `Type=notify` / `NotifyAccess=all` / `WatchdogUSec=2min`, and
  `WatchdogTimestamp` was populated **in the same second** it started — so
  `READY=1` arrived immediately on the Pi's real mawk. `Starting` → `Started`
  with no delay, i.e. `Type=notify` costs the deploy nothing.
- The ping then advanced on an exact 30s cadence — 13:39:27, 13:39:57,
  13:40:27, 13:40:57 — with `NRestarts=0` and `Result=success`.
  **This is the evidence that was missing.** A ping can only be produced by the
  awk program executing a tick line, so a moving `WatchdogTimestamp` on the Pi
  is direct proof the matcher is running — the precise thing that was silently
  false from 07-28 to 08-01 while the unit read `active` throughout.
- Both new `verify-pi` checks passed against prod (watchdog freshness, and
  `ActiveEnterTimestamp` vs script/env mtimes).

### Still open

- **Soak.** Only a few minutes of prod observation so far. Watch
  `journalctl -u radiobox-librespot-driftwatch` over a day: any `Watchdog
  timeout` entry while librespot is healthy would mean `WatchdogSec=120s` is
  too tight for a busy Pi, not that the matcher is broken. Raise it (or the
  tick headroom multiple) if so. This is the only thing keeping the issue open.
- The heartbeat proves the matcher runs; it does not prove the matcher is
  *correct*. A signature that never matches anything still beats happily. That
  gap belongs to corpus-replay gating, not here.
