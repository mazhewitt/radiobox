# Epic: Self-healing unattended operation

Status: epic — in progress (members #1 + #2 shipped 2026-06-03; #3–#5 open)
Reported: 2026-06-01
Reporter: mazda (reliability & stability theme)

> **Progress 2026-06-04:** members #1 (`wakeword-frozen-loop-watchdog`) and #2
> (`wakeword-capture-thread-wedges-under-load`) shipped together as the archived
> change `2026-06-03-wakeword-self-healing-audio-loop` (both PREVENT + RECOVER
> halves: bounded capture read + `sd.InputStream` reopen, audio-loop liveness
> timestamp, `/health` 503-on-stall, and a `HealthCmd`/`HealthOnFailure` Quadlet
> restart). Their `.scratch/` notes were deleted on close. The reusable
> healthcheck+restart pattern they established is what #3 generalises.

## Thesis

The production target is a **fixed, unattended kitchen Pi** — nobody SSHes in to
fix it. Yet today multiple failure modes end in a *permanent dead state that
only a human restart recovers*, and in every case the systemd unit stays
`active (running)` so neither systemd nor the operator-pull `health-check.sh`
has a signal to act on. The box looks healthy and isn't.

**Root deficiency:** no `.container` template uses `HealthCmd`/`HealthOnFailure`
anywhere (verified across all 9 Quadlet templates, 2026-06-01). There is no
closed-loop self-healing tier — only operator-pull (`device-health` spec) and
orchestrator-routing (`vm-service-health` spec) layers.

This epic closes that gap: detect "alive but dead" and recover automatically.

## Member issues (impact order)

1. ~~**wakeword-frozen-loop-watchdog**~~ — *keystone — SHIPPED 2026-06-03* in
   `2026-06-03-wakeword-self-healing-audio-loop` (archived). Audio-loop liveness
   → `/health` 503 on stall → Quadlet auto-restart. Recovered the freeze repro'd
   twice in 24h on the kitchen Pi (one 12-hour overnight outage). `.scratch/`
   note deleted on close.
2. ~~**wakeword-capture-thread-wedges-under-load**~~ — *root cause — SHIPPED
   2026-06-03* in the same change. Bounded `q.get()` + `sd.InputStream` reopen on
   xrun prevents the freeze at source. Shipped as the pair with #1 (prevent +
   recover). `.scratch/` note deleted on close.
3. **[[service-healthcheck-auto-restart-all-containers]]** — *systemic, ready-for-agent.*
   Generalise the healthcheck+restart pattern across orchestrator, resolver,
   piper, audio-tee. Turns "one service self-heals" into "the stack self-heals".
   Central caveat: don't restart-loop the resolver on VPN-degraded (200-by-design).
4. **[[librespot-connect-session-drift]]** — *known pain, ready-for-agent (mechanism) / needs design (probe).*
   Connect device drifts after hours; only a restart recovers. Rides #3's
   pattern with a librespot-specific liveness probe.
5. **[[orchestrator-llm-picks-no-tool]]** — *UX reliability, needs-info.*
   Empty-transcript / validation turns bubble up as HTTP 500 and the user hears
   nothing — indistinguishable from "wake broken". Convert to a spoken "didn't
   catch that". Different axis (per-turn, not process recovery) but same
   user-facing symptom: the box looks dead and isn't. Keep `needs-info` until
   the log-frequency investigation runs (step 1 of that issue).

## Sequencing

- ~~**First change:** #1 + #2 together~~ — **DONE 2026-06-03** (highest-severity,
  confirmed total outage; two halves of the same wakeword fault).
- **Next (now front of queue):** #3 — generalise the reusable pattern; #1's
  Quadlet edit is the first instance of it, so there's a natural hand-off.
- **Then:** #4 (depends on #3's mechanism), #5 (independent, do anytime).

## Deliberately adjacent, not in this epic

- [[make-deploy-podman-machine-precheck]] — deploy-time reliability, not runtime.
- [[xvf3800-pcm-resets-on-usb-enum]] — config volatility degrading AEC quality;
  not an outage.

These are real and worth doing, but they belong to "deploy/config stability",
a different axis than runtime self-healing.
