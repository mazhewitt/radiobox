# Epic: Self-healing unattended operation

Status: epic — in progress (#1 + #2 shipped 2026-06-03; #3 promoted 2026-06-04; #4–#5 open)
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
3. **Quadlet healthcheck + auto-restart for every container** — *IMPLEMENTED +
   VALIDATED 2026-06-05*, archived `openspec/changes/archive/2026-06-05-generalise-container-healthchecks/`
   (scratch source removed on close). Scoped to the three first-party HTTP services
   (orchestrator :8080, resolver :3000, piper :8091); copies the shipped wakeword
   `Health*` stanza, port-swapped. **audio-tee dropped** — deprecated, replaced
   by `direct-48k`; no healthcheck on a daemon being removed. Central caveat is a
   normative requirement: probe resolver `/health` (200-by-design), never
   `/status`. Validated on UTM: all three `healthy`; induced freeze → kill →
   systemd restart in ~2 probe intervals; resolver-degraded regression guard
   holds. From-scratch gate green. Two critic-driven fixes landed with it: `curl`
   added to the orchestrator+resolver images (the probe execs it), and the
   orchestrator `/health` probes its deps concurrently (`tokio::join!`) so a
   slow dependency can't exceed `--max-time` and false-kill a live brain.
   **Spun off:** the from-scratch gate exposed a *separate* pre-existing crash —
   control_lights fail-fasts on a missing Hue app_key — now fixed to **degrade**
   (boot without Hue), see that issue's note.
4. **[[librespot-connect-session-drift]]** — *own change; does NOT ride #3's pattern.*
   Connect device drifts after hours; only a restart recovers. Exploration
   2026-06-04 found this can't use the in-container probe (upstream image; drift
   only observable via the orchestrator's Spotify Web API). Recovery is
   orchestrator-reactive (transfer-500 → restart sibling), with repro + sibling-
   restart unknowns to design. Excluded from #3's change.
5. **[[orchestrator-llm-picks-no-tool]]** — *UX reliability, needs-info.*
   Empty-transcript / validation turns bubble up as HTTP 500 and the user hears
   nothing — indistinguishable from "wake broken". Convert to a spoken "didn't
   catch that". Different axis (per-turn, not process recovery) but same
   user-facing symptom: the box looks dead and isn't. Keep `needs-info` until
   the log-frequency investigation runs (step 1 of that issue).
6. **[[driftwatch-liveness-not-observable]]** — *who watches the watcher;
   `ready-for-agent`, added 2026-08-01.* The recovery mechanism built for #4
   inherited the exact property it exists to defeat: it reports
   `ActiveState=active` while not watching. Three instances in five days —
   stale matcher after a deploy, mawk never executing the program, and the
   still-open case of the matcher dying while bash waits on the pipeline —
   none of which systemd or `verify-pi` could see. This is the epic's blind
   spot in miniature: every fix above adds a self-healing mechanism, and none
   of them is itself monitored.

## Sequencing

- ~~**First change:** #1 + #2 together~~ — **DONE 2026-06-03** (highest-severity,
  confirmed total outage; two halves of the same wakeword fault).
- ~~**Next:** #3 — generalise the reusable pattern~~ — **PROMOTED 2026-06-04** as
  `generalise-container-healthchecks` (orchestrator/resolver/piper; audio-tee
  dropped as deprecated). Awaiting `/opsx:apply`.
- **Then:** #4 — now known to be a *separate* mechanism (orchestrator-reactive),
  not a rider on #3's in-container probe; #5 (independent, do anytime).
- **#6 does not wait on #4 closing.** #4 stays open pending a natural-drift
  observation, which is a matter of waiting; #6 is actionable now and every
  week it is deferred is a week the recovery path can be silently dead again.
  The two failures it has already caused were each found by hand, mid-outage,
  after the thing they were meant to prevent had happened.

## Deliberately adjacent, not in this epic

- [[make-deploy-podman-machine-precheck]] — deploy-time reliability, not runtime.
- [[archive/xvf3800-pcm-resets-on-usb-enum]] — config volatility degrading AEC quality;
  not an outage.

These are real and worth doing, but they belong to "deploy/config stability",
a different axis than runtime self-healing.
