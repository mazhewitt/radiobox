# Proposal: add-rank-fallback-alerting

## Why

The on-demand LLM ranker was 100% dead in prod for ≥ a month (2026-06-15 →
2026-07-12) and nothing noticed. Design decision 5 of
`openspec/changes/archive/2026-05-05-on-demand-candidate-ranking` makes Ollama
failure degrade *silently* to "play deterministic index 0", so a total ranker
outage is indistinguishable from normal operation in every health surface we
have — the same alive-but-dead health-probe gap named in the 2026-07 bug-storm
assessment. Users heard confidently wrong programmes ("the today programme" →
*Farming Today*) instead of any error. The underlying outage is fixed
(`e49c93e`, native `/api/chat` + `think:false`), but a recurrence — a model
swap, an Ollama upgrade, a prompt change re-triggering thinking mode — would be
invisible again today.

The signal already exists and already ships: every on-demand resolve logs
exactly one `rank_path` value (`deterministic_clear`, `llm_ranked`, `llm_none`,
`llm_invalid`, `fallback_deterministic`, `fallback_low_confidence`,
`low_confidence`) from `radiobox-orchestrator`, and those lines land in Loki on
aduki-nas. Nothing consumes them. Promotes
`.scratch/on-demand-search-accuracy/02-fallback-rate-alerting.md`
(ready-for-agent, slice 2 of the 2026-07-12 asked-vs-served audit).

## What Changes

- **Provisioned Grafana alert rule on the Loki datasource** (alongside the
  existing "Radiobox — Wake Confidence" provisioning in
  `deploy/nas/loki-grafana/`): over a rolling 24 h window, compute
  `failures / all LLM-branch outcomes` where failures =
  `fallback_deterministic | fallback_low_confidence | llm_invalid` and
  LLM-branch = failures + `llm_ranked | llm_none`. Fire when the ratio is 1.0
  over ≥3 LLM-branch turns — "the ranker never succeeds", not a soft
  percentage; transient blips are already absorbed by the ranker's own retry,
  and on-demand traffic is low-volume (a few turns/day), hence the long window.
  `deterministic_clear` / `low_confidence` turns never touch Ollama and are
  excluded.
- **Rank-path visibility panel**: a small "On-demand ranking" dashboard row
  showing the `rank_path` breakdown over time, so the ratio is glanceable and
  the alert state has a home.
- **Delivery** reuses whatever notification path the Grafana stack already has;
  if none is configured, a visible firing alert state on the dashboard is the
  minimum viable version. This change does NOT build a new notification
  channel.

## Capabilities

### Modified Capabilities

- `log-aggregation`: gains an alerting requirement — the central store's
  shipped signals SHALL drive a provisioned alert when the on-demand ranker's
  LLM branch persistently fails, so silent degradation to deterministic
  fallback becomes visible within a day instead of after a month.

## Impact

- **Deploy (NAS):** `deploy/nas/loki-grafana/` — Grafana provisioning YAML
  (alert rule + dashboard row) in the compose stack on aduki-nas; README recipe
  reference extended. Legacy Synology Docker applies: `docker` needs sudo,
  compose is v1.
- **Orchestrator:** no code change — `rank_path` emission in
  `crates/radiobox-orchestrator/src/on_demand.rs` is the (existing) contract
  this consumes.
- **Verification:** the alert rule must evaluate correctly against real data.
  The Pi still runs the pre-fix binary at time of writing, so the last month of
  real `fallback_deterministic` lines should fire the alert immediately on
  deploy — that's the acceptance demonstration. If the ranker fix deploys
  first, verify by pushing a synthetic fallback burst into Loki (logcli/curl)
  instead. No dev-VM surface: the VM ships no logs to Loki.
