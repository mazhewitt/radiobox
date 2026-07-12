# log-aggregation — delta

## ADDED Requirements

### Requirement: Persistent on-demand ranker failure raises a provisioned alert

The central log stack SHALL evaluate a provisioned alert rule over the shipped
orchestrator `rank_path` outcomes: over a rolling 24-hour window, the rule
SHALL fire when at least 3 LLM-branch outcomes occurred and **all** of them are
failures, where failures are `fallback_deterministic`,
`fallback_low_confidence`, or `llm_invalid`, and LLM-branch outcomes are those
plus `llm_ranked` and `llm_none`. Outcomes that never invoke the LLM
(`deterministic_clear`, `low_confidence`) SHALL NOT count toward either side of
the ratio. The firing alert SHALL be visible to an operator at minimum as an
alert state in Grafana, delivered through the stack's existing notification
path if one is configured; this capability does not require a new notification
channel.

#### Scenario: A dead ranker becomes visible within a day

- **GIVEN** the on-demand ranker's Ollama calls fail on every attempt (e.g. a
  model or endpoint regression)
- **WHEN** 3 or more ambiguous on-demand turns occur within a 24-hour window,
  each logging a failure `rank_path`
- **THEN** the alert rule enters a firing state visible in Grafana

#### Scenario: Healthy operation does not fire

- **WHEN** the 24-hour window contains at least one successful LLM-branch
  outcome (`llm_ranked` or `llm_none`) alongside any failures
- **THEN** the alert rule does not fire

#### Scenario: Low traffic does not false-positive

- **WHEN** fewer than 3 LLM-branch outcomes occur in the 24-hour window, even
  if all of them are failures
- **THEN** the alert rule does not fire

#### Scenario: Deterministic-clear turns are excluded

- **WHEN** the window contains many `deterministic_clear` outcomes and 3
  LLM-branch failures with no LLM-branch successes
- **THEN** the alert rule fires — the deterministic turns neither mask nor
  dilute the failure ratio

### Requirement: Ranking alert rule and visibility are provisioned as code

The alert rule and an accompanying `rank_path` breakdown dashboard panel SHALL
be provisioned declaratively within the central log stack's existing
deployment model (the compose/provisioning tree on the central host), not
hand-created in the Grafana UI, so they survive stack redeploys and are
reviewable in the repository.

#### Scenario: Stack redeploy preserves the alert

- **WHEN** the central log stack is torn down and re-provisioned from the
  repository's deploy tree
- **THEN** the ranking alert rule and dashboard panel exist and evaluate
  without manual UI steps
