# Inference liveness probes — follow-ups from `ranker-liveness-probe`

Hoisted 2026-09-13 when `openspec/changes/archive/2026-09-13-ranker-liveness-probe/` was archived
(now `openspec/changes/archive/2026-09-13-ranker-liveness-probe/`). That change
shipped the synthetic ranker probe + `/health.ranker` block (in prod: `status:
ok`, probing every 15 min). Its task group 2 listed four things it deliberately
did not do; each is one file here so they can be triaged and picked up
independently.

| # | Issue | Status |
|---|---|---|
| 01 | Alert on a degraded probe from Grafana | ready-for-agent |
| 02 | Read the `ranker` block in `health-check.sh` / `verify.yml` | ready-for-agent |
| 03 | Same probe treatment for scoped intent extraction and the picker | ready-for-human (decide scope) |
| 04 | Boot-wiring smoke test for `warm_inference_services` | ready-for-agent |
