## 1. Wakeword Health Surface

- [ ] 1.1 [satellite] Add a loopback-only wakeword `/health` endpoint in `satellite/src/wakeword.py`, including a shared runtime health snapshot with the fields required by the `wake-word-loop` spec.
- [ ] 1.2 [satellite] Extend `satellite/tests/` to cover healthy ALSA mode, disabled mode, fixture mode on a null-audio host, and orchestrator-unreachable health responses.
- [ ] 1.3 [satellite] Wire any required wakeword health configuration defaults into the container/unit setup without adding LAN exposure or new runtime dependencies.

## 2. Device Health Checker

- [ ] 2.1 [vm] Add `deploy/satellite/health-check.sh` using the existing remote-target resolution so it can run target-local `systemctl` and loopback `/health` checks against the configured VM target.
- [ ] 2.2 [vm] Implement the checker’s aggregation rules and output modes so the default run prints a terse human summary, `--json` emits the full machine-readable payload, and overall status exits as `0=healthy`, `1=degraded`, `2=failed`.
- [ ] 2.3 [vm] Add a focused non-live test surface for the checker’s aggregation and classification logic so healthy, degraded, failed, and skipped outcomes are covered without BBC fixtures.

## 3. Docs And Operator Flow

- [ ] 3.1 [vm] Update the deploy runbooks and related docs to position `deploy/satellite/health-check.sh` as the first-line runtime check and `deploy/satellite/verify.sh` as the deeper validation path.
- [ ] 3.2 [vm] Document which conditions are treated as healthy, degraded, failed, or skipped, including how Tier 2/3 resolver degradation differs from a full service outage.