# Epic: Self-healing unattended operation

Status: epic — tracking only (individual issues carry their own triage state)
Reported: 2026-06-01
Reporter: mazda (reliability & stability theme)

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

1. **[[wakeword-frozen-loop-watchdog]]** — *keystone, ready-for-agent.*
   Audio-loop liveness → `/health` 503 on stall → Quadlet auto-restart.
   Recovers from the freeze. Repro'd twice in 24h on the kitchen Pi (one
   12-hour overnight outage).
2. **[[wakeword-capture-thread-wedges-under-load]]** — *root cause, ready-for-agent.*
   Bounded `q.get()` + `sd.InputStream` reopen on xrun. Prevents the freeze at
   source. **Ship as a pair with #1** (prevent + recover).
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

- **First change (promoting now):** #1 + #2 together — highest-severity,
  confirmed total outage, and they're two halves of the same wakeword fault.
- **Second:** #3 — establishes the reusable pattern; #1's Quadlet edit is the
  first instance of it, so there's a natural hand-off.
- **Then:** #4 (depends on #3's mechanism), #5 (independent, do anytime).

## Deliberately adjacent, not in this epic

- [[make-deploy-podman-machine-precheck]] — deploy-time reliability, not runtime.
- [[xvf3800-pcm-resets-on-usb-enum]] — config volatility degrading AEC quality;
  not an outage.

These are real and worth doing, but they belong to "deploy/config stability",
a different axis than runtime self-healing.
