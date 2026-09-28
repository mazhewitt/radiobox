# Resolver `/health` requests never complete while the VPN readiness check times out

Status: ready-for-human (2026-09-28 — deployed to the Pi 09-27; OpenSpec change `live-readiness-timeout-not-geoblock` ARCHIVED 2026-09-28 with its task 2.2 carried HERE as the one open item: Fusion VM repro — make the readiness probe unreachable and loop `curl -m 10 -w '%{time_total}' :3000/health`; every request must return promptly with the last known `vpn` block. Do it on the next VM session, then close) — was: code landed 2026-09-24 with bbc-live-stall-recovery/03; the Fusion VM repro (step 2) is owed after the next deploy-vm, then close — was: ready-for-agent (decided 2026-09-23, Maz — fix now, implemented together with bbc-live-stall-recovery/03; VM repro becomes the regression check, not a gate) — was: needs-info (filed 2026-09-23) — one Loki observation from the 60-day `bbc-vpn-uk-exit-blocked/03` measurement; not yet known whether requests really hang or only their completion line is missing.
Reported: 2026-09-23
Reporter: Claude (side finding of the follow-on 2 measurement, see
`.scratch/archive/bbc-vpn-uk-exit-blocked/03-degraded-mode-global-content.md` → Comments)

## Evidence

During two of the three September `connected:false` windows — all
`reason:check_timeout`, two lining up with resolver container restarts
(09-21 10:36:44, 09-22 07:05:20 / 08:08:39) — about 23 % of resolver `/health`
requests logged an `incoming` line with no matching `request completed`:

| Window | `/health` in | completed |
|---|---|---|
| B | 340 | 261 |
| D | 457 | 323 |

Consequence if real: anything polling `/health` (orchestrator deep-health,
`health-check.sh`, verify) stalls to its own timeout exactly when the resolver
is least healthy — an alive-but-dead probe gap (memory `bug-storm-2026-07-assessment`).

## What decides it

1. Does `/health` await the VPN readiness check inline? Read the handler in
   `resolver/src/index.ts` — if it awaits a fresh check (with the check's own
   timeout) rather than returning the last cached readiness, the hang is by design.
2. Reproduce on the Fusion VM: point the readiness check at an unreachable
   target (or stop gluetun) and `curl -m 10 -w '%{time_total}' :3000/health`
   in a loop; compare against the resolver log's completion lines.

## Comments

- 2026-09-23 (Claude, filing): question 1 answered from code — `/health`
  (`resolver/src/index.ts:254`) → `getServiceHealth` (`health.ts:26`) **awaits**
  `getVpnReadiness()` (`vpn.ts:71`), which runs a fresh `bbc.co.uk/userinfo` check
  inline whenever the 10 s cache is stale, with no single-flight (concurrent stale callers
  each start their own check). So a slow check does block `/health` by design. But a
  bounded check should still *complete*; "never logged a completion" fits requests in
  flight when the container was killed better — and windows B/D line up with resolver
  restarts (possibly the Quadlet HealthCmd timing out on exactly this inline check and
  restarting the unit). Still needs the VM repro (step 2) before sizing a fix; the likely
  fix shape is "`/health` returns last-known readiness, refresh in the background".

- 2026-09-23 (Claude): another data point, this one without a container restart.
  18:47:14–18:47:56 CEST on the Pi: `/health` took 1.7 s and then exactly 5.0 s
  (req-1q3/1q5/1q6), with `vpn readiness connected:false reason:check_timeout`
  at 18:47:53. These requests *did* complete. They ran into the 5 s readiness
  bound instead of hanging. The trigger was lossy Pi Wi-Fi, not a geo-block.
  See `.scratch/bbc-live-stall-recovery/`.

- 2026-09-23 (Maz, via Claude, batch triage): **decision: fix now, bundled into `.scratch/bbc-live-stall-recovery/03`.** Fix shape: `getVpnReadiness()` gets single-flight, `/health` returns the last-known readiness immediately and refreshes in the background. A unit test pins that `/health` does not await a slow check. The VM repro (step 2) is run after the change to confirm, not before it. Close this file when 03 lands.

- 2026-09-24 (scratch-loop): **landed together with `.scratch/bbc-live-stall-recovery/03`** (same commit, same OpenSpec change `live-readiness-timeout-not-geoblock`). `getVpnReadiness` is single-flight: concurrent stale callers share one probe, and a generation counter guards against `clearVpnCache` races. `/health` uses `getLastKnownVpnReadiness`, which returns the cached value at once, even if stale, and refreshes in the background. Only the very first call, with nothing cached, awaits the bounded probe. `healthNonBlocking.test.ts` drives the real vpn module with a hanging fetch. `last_check` in `/health` can now be up to TTL + poll interval + 5 s old (about 30 s at the 15 s healthcheck). The vm-service-health delta states this. Still owed: the VM repro (step 2), run after deploy to confirm.
