# Alert on a degraded ranker probe from the Grafana stack

Status: ready-for-human (rule provisioned 2026-09-20; live proof owed: stop the Studio Ollama ≥20 min, watch it fire and clear; then close)
Reported: 2026-07-28
Reporter: claude (ranker-liveness-probe design)

## What

`/health.ranker` now flips to `degraded` within 15 minutes of Ollama going
wrong, but nothing *watches* it. The only provisioned alert is the
`log-aggregation` 24-hour `rank_path` fallback-rate rule, which needs a
minimum number of LLM-branch outcomes before it may fire — so a dead ranker on
a quiet day is still invisible for a day.

## Fix shape

The probe logs an outcome line each run (orchestrator unit, `ranker_probe`).
Add a Grafana alert rule under `deploy/nas/loki-grafana/` that fires when the
most recent probe line within the last 30 min carries the degraded status,
with the same contact point as the fallback-rate alert. Keep the existing
24 h rule — the two are complementary (see the `content-resolution`
requirement "Ranker liveness is probed continuously…", last paragraph).

Test surface: the provisioning files are plain YAML under
`deploy/nas/loki-grafana/provisioning/`; the existing rule is the template.
Verify by stopping Ollama on the Studio for 20 min and watching the alert fire,
then restart and watch it resolve.

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): rule provisioned as
  `deploy/nas/loki-grafana/grafana/provisioning/alerting/ranker-probe-degraded.yml`
  (own group `radiobox-ranker-liveness` — Grafana keys groups by
  orgId+folder+name, so reusing `radiobox-on-demand-ranking` would have replaced
  the 24 h rule). **Deviation:** the healthy probe path logs at `debug!`
  (`ranker_probe.rs:126`) and prod ships `RUST_LOG=info`, so "most recent probe
  is degraded" is not expressible; the rule fires on ≥1 `ranker liveness probe
  DEGRADED` line in [20m] and therefore CLEARS 20 min after the last degraded
  probe, not at first recovery. Follow-up: add `info!(target: "ranker_probe",
  "ranker liveness probe ok")` on the healthy path and reshape to A≥1 && B==0
  over 30 m. Tests: `deploy/_lib/tests/test_alert_rules_provisioned.py` (uid
  uniqueness across all rule files, datasource uid, LogQL fragments isolated to
  `expr:` blocks). Spec: ADDED requirement in
  `openspec/changes/degradation-alerts/specs/log-aggregation/spec.md`. Delivery
  is Grafana alert state (no contact point exists — repo-wide blocker). Also
  owed: `deploy/nas/deploy-loki-grafana.sh:189` only post-verifies
  rank-fallback.yml; extend to the new files.
- 2026-09-20 (scratch-loop, follow-up): healthy probe now logs
  `info!("ranker liveness probe ok")` (was `debug!`, invisible under
  `RUST_LOG=info`); rule reshaped to A(DEGRADED)≥1 && B(ok)==0 over [30m] —
  fires within one probe interval of degradation, CLEARS at the first healthy
  probe. Tests: tracing capture in `tests/ranker_liveness_probe.rs` (+2, RED
  first, both literals mutation-checked), `test_alert_rules_provisioned.py`
  (+1, guards both fragments and the math). cargo EXIT=0; validate ok; the
  ADDED requirement in `degradation-alerts` updated to the new semantics.
