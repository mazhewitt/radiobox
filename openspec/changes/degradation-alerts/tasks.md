## 1. Ranker liveness probe alert

- [x] 1.1 `ranker-probe-degraded.yml` — group `radiobox-ranker-liveness`, folder Radiobox, 5 min evaluation, fires on ≥ 1 `ranker liveness probe DEGRADED` line in 20 min, `noDataState: OK`, NoData→0 reduce
- [x] 1.2 Header comment records why the rule is a window count and not "the latest probe": the healthy path logs at `debug!` and the orchestrator ships at `RUST_LOG=info`, so no success series exists
- [x] 1.3 README section "Ranker liveness probe alert"

## 2. VPN exit alerts

- [x] 2.1 `vpn-geo-blocked.yml` — impact rule (`vpn_unavailable` skip spans + `"degraded":true` on `resolver.tier2`, 1 h) and proactive rule (`vpn readiness` `connected:false` ≥ 1 && `connected:true` == 0, 15 m), distinct uids and summaries
- [x] 2.2 README section "VPN exit alerts", including the copied delivery-blocker note

## 3. Resolver readiness emitter

- [x] 3.1 `startVpnReadinessLog` / `readinessLogIntervalMs` in `resolver/src/vpn.ts`; one pino line per interval with `connected`, `detected_country`, `reason`; timer `unref`'d; a throwing check never kills the timer
- [x] 3.2 Wired from `start()` in `resolver/src/index.ts` with the app logger
- [x] 3.3 Vitest with fake timers: two ticks → two lines; the two failure modes are distinguishable; interval 0 → no timer; env parsing incl. garbage → default

## 4. Guards

- [x] 4.1 `deploy/_lib/tests/test_alert_rules_provisioned.py` — dependency-free contract guard over every alerting file (apiVersion, folder, globally unique uids, datasource uid, not paused) plus the LogQL fragments each new rule exists to match

## 5. Spec deltas (this change directory)

- [x] 5.1 ADDED requirements in `log-aggregation`

## Needs a human (live verification)

- [ ] H1 Stop Ollama on the Mac Studio for ≥ 20 min and watch `Ranker liveness probe degraded` fire; restart it and watch it clear (expect up to 20 min of lag on the clearing edge — see 1.2)
- [ ] H2 Point the resolver at a non-UK exit and watch both VPN rules: the proactive rule within ~1 min unprompted, the impact rule after one spoken BBC request
- [ ] H3 Reload provisioning on the NAS (restart the `grafana` container) and confirm all four rules appear in the Radiobox folder — a malformed or duplicate-uid file is dropped silently

## Follow-ups (not in this change)

- [x] Add `info!(target: "ranker_probe", "ranker liveness probe ok")` on the healthy probe path, then reshape the ranker rule to `A ≥ 1 && B == 0` over 30 min. Done 2026-09-20: `ranker_probe.rs` logs the healthy outcome at INFO, and `ranker-probe-degraded.yml` now counts both message texts over 30 min, so the alert clears at the first recovery.
- `deploy/nas/deploy-loki-grafana.sh` only verifies `rank-fallback.yml` on the NAS after a deploy; extend it to the new files.
- Alert delivery (ntfy) is still unimplemented repo-wide.
