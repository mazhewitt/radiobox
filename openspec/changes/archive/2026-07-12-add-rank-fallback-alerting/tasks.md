# Tasks: add-rank-fallback-alerting

## 1. Provisioning (repo)

- [x] 1.1 Write the LogQL alert rule as Grafana provisioning YAML under
      `deploy/nas/loki-grafana/` (alongside the wake-confidence dashboard
      provisioning): 24 h window, fire when failure outcomes
      (`fallback_deterministic|fallback_low_confidence|llm_invalid`) ≥ 3 AND
      success outcomes (`llm_ranked|llm_none`) = 0, matching on the
      orchestrator's `on-demand ranked` lines
      (`{unit="radiobox-orchestrator.service"}`)
- [x] 1.2 Add an "On-demand ranking" dashboard row with the `rank_path`
      breakdown over time (count_over_time per outcome) so the ratio is
      glanceable
- [x] 1.3 Wire delivery to the stack's existing notification path if one is
      configured; otherwise document that dashboard alert state is the surface
      (decide during implementation — do not build a new channel)
- [x] 1.4 Extend `deploy/nas/loki-grafana/README.md` with the rule, its
      threshold rationale, and the fire-drill recipe

## 2. Deploy and verify (aduki-nas)

- [x] 2.1 Redeploy the stack on aduki-nas (`ssh adukiman@aduki-nas.local`,
      `cd /volume1/docker/radiobox-loki-grafana`, sudo docker + compose v1
      `docker-compose -f compose.yml up -d`) and confirm the rule and panel
      appear in Grafana provisioned state
- [x] 2.2 Fire verification: if the Pi still runs the pre-fix orchestrator, the
      existing month of real `fallback_deterministic` lines must put the rule
      into firing state immediately; otherwise push a synthetic ≥3-line
      fallback burst into Loki (logcli/curl) and confirm firing
- [ ] 2.3 Recovery verification: after the ranker fix is deployed to the Pi and
      a real ambiguous turn logs `rank_path="llm_ranked"`, confirm the alert
      clears within one evaluation window
      (deferred at archive time 2026-07-12 — the ranker fix `e49c93e` is not
      yet deployed to the Pi; verify when it ships)
- [x] 2.4 Archive this change and delete
      `.scratch/on-demand-search-accuracy/02-fallback-rate-alerting.md`
