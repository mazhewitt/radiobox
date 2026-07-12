# Ranker slice 2: alert on rank_path fallback rate — a dead ranker must not be silent

Status: promoted → openspec/changes/add-rank-fallback-alerting (2026-07-12; delete this file when that change archives)
Reported: 2026-07-12
Reporter: mazda (slice 2 of 4; pairs with [[01-ranker-dead-thinking-timeout]])

## What

The ranker was 100% dead for ≥ a month and nothing noticed, because design
decision 5 of `openspec/changes/archive/2026-05-05-on-demand-candidate-ranking`
makes Ollama failure degrade *silently* to "play deterministic index 0". A 100%
failure rate is indistinguishable from normal operation in every health surface
we have. This is the same alive-but-dead health-probe gap pattern as the
2026-07 bug-storm assessment.

The signal already exists: every on-demand resolve logs exactly one
`rank_path` value (`deterministic_clear`, `llm_ranked`, `llm_none`,
`llm_invalid`, `fallback_deterministic`, `fallback_low_confidence`,
`low_confidence`), and the lines ship to Loki on aduki-nas. Nothing consumes it.

## Approach

Grafana alert rule on the Loki datasource (provisioned alongside the existing
"Radiobox — Wake Confidence" dashboard in `deploy/nas/loki-grafana/`):

- Metric: over a 24 h window,
  `count(rank_path=fallback_* or llm_invalid) / count(all LLM-branch outcomes)`
  where LLM-branch outcomes = `llm_ranked|llm_none|llm_invalid|fallback_*`.
  Deterministic-clear turns are excluded — they never touch Ollama, and on-demand
  traffic is low-volume (a few turns/day), hence the long window.
- Threshold: alert when the ratio is 1.0 over ≥3 LLM-branch turns (i.e. "the
  ranker never succeeds"), not a soft percentage — transient blips are already
  absorbed by the ranker's own retry.
- LogQL sketch:
  `count_over_time({unit="radiobox-orchestrator.service"} |= "on-demand ranked" |~ "fallback_deterministic|fallback_low_confidence|llm_invalid" [24h])`
  vs the same over `llm_ranked|llm_none`.
- Delivery: whatever notifier the Grafana stack already has configured; if none,
  a visible alert state on the dashboard is the minimum viable version — decide
  during implementation, don't build a new notification channel for this.
- Optionally also panel the rank_path breakdown on a small "On-demand ranking"
  dashboard row so the ratio is glanceable.

## Test surface

- Alert rule provisioning is YAML under `deploy/nas/loki-grafana/` — validate by
  `docker-compose` restart on the NAS and checking the rule appears and
  evaluates (legacy Synology Docker: `docker` needs sudo, compose is v1).
- Fire drill: temporarily point the dev... (no Loki on the VM) — instead replay:
  push a synthetic `fallback_deterministic` burst into Loki with `logcli`/curl
  and confirm the rule fires; or accept a manual verification note that the
  query returns the correct ratio over the *existing* month of real fallback
  lines (which should fire the alert immediately on deploy — that's the point).

## Where it lives

- `deploy/nas/loki-grafana/` — Grafana provisioning (dashboards + alert rules), compose stack on aduki-nas
- `crates/radiobox-orchestrator/src/on_demand.rs` — rank_path log emission (no change expected; reference)
- `deploy/nas/loki-grafana/README.md` — recipe reference to extend

## Related

- [[01-ranker-dead-thinking-timeout]] — the outage this would have caught in a day
