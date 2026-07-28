## MODIFIED Requirements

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

This rule is traffic-dependent by design, and therefore does NOT cover a
low-traffic window: the 3-outcome floor exists to stop a single unlucky turn
raising an alert, and the unavoidable consequence is that the rule cannot
distinguish a healthy ranker from an absence of on-demand traffic. Silence from
this rule SHALL NOT be read as evidence that the ranker is alive. Continuous,
traffic-independent coverage of that gap is provided by the ranker liveness
probe specified in the `content-resolution` capability, which exercises the
ranker on a background schedule and surfaces its last outcome on the
orchestrator's health endpoint. The two are complementary and neither replaces
the other: this rule catches a ranker that fails against *real* queries the
probe's fixed synthetic query would not reproduce, while the probe catches a
ranker that is dead during a quiet period.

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

#### Scenario: A quiet window's ranker health comes from the liveness probe

- **GIVEN** a 24-hour window with fewer than 3 LLM-branch outcomes, so this
  alert rule is silent
- **AND** the on-demand ranker is in fact dead
- **THEN** the ranker liveness probe reports degraded on the orchestrator's
  health endpoint
- **AND** the silence of this alert rule is not evidence of ranker health
