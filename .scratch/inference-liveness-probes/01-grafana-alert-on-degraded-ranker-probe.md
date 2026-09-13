# Alert on a degraded ranker probe from the Grafana stack

Status: ready-for-agent (hoisted 2026-09-13 from `ranker-liveness-probe` task 2.1)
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
