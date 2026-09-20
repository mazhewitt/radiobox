## ADDED Requirements

### Requirement: A degraded ranker liveness probe raises a provisioned alert

The central log stack SHALL provision an alert rule that fires when the
orchestrator's synthetic ranker liveness probe reports a degraded outcome
within a window of at least one probe interval plus slack, independently of
how much on-demand traffic occurred. This rule SHALL coexist with the rolling
24 h `rank_path` fallback-rate rule rather than replace it: the fallback-rate
rule requires a minimum number of LLM-branch outcomes and therefore cannot
distinguish a dead ranker from an idle box.

The probe SHALL emit a log line on BOTH outcomes at a severity the deployed
log level ships, so the rule's condition is "at least one degraded probe line
AND no healthy probe line in the window". The rule SHALL therefore return to
the normal state within one probe interval of the first healthy probe, rather
than one window after the last degraded one.

#### Scenario: Ollama is dead and nobody has spoken to the box

- **WHEN** the ranker liveness probe records a degraded outcome and no
  on-demand query has been made all day
- **THEN** the provisioned alert rule enters the firing state within one probe
  interval, without waiting for any spoken turn

#### Scenario: A healthy ranker does not fire the rule

- **WHEN** every probe in the window succeeded, so no degraded probe line was
  emitted and the degraded Loki query returns no data
- **THEN** the rule stays in the normal state rather than alerting on the
  empty result

#### Scenario: A recovered ranker clears the alert at the first healthy probe

- **WHEN** the rule is firing and the very next probe succeeds, emitting a
  healthy probe line while degraded lines are still inside the window
- **THEN** the rule returns to the normal state on its next evaluation rather
  than waiting for the degraded lines to age out of the window

#### Scenario: Delivery is alert state until a contact point exists

- **WHEN** the rule fires and the stack has no contact point configured
- **THEN** the firing state is visible on the Grafana Alerting page and on any
  alert-list panel, and the rule inherits the default notification policy
  automatically if a notifier is later added

### Requirement: A VPN exit that is not UK-usable raises a provisioned alert

The central log stack SHALL provision alert rules that make a non-UK-usable
VPN exit visible to an operator, both when a listener has hit it and before
anyone has spoken to the box. The rules SHALL distinguish these two questions
as separate alerts with distinct identities and summaries. Neither signal SHALL
be promoted into a container health check, because failing the resolver's
health probe on VPN state would restart-loop a working browser session.

#### Scenario: A listener hits the geo-block

- **WHEN** the resolver refuses on-demand BBC audio with a
  `vpn_unavailable` skip reason, or serves live radio from the international
  feed with the degraded attribute set
- **THEN** the impact alert enters the firing state, and its summary says a
  user just hit the geo-block

#### Scenario: The exit is blocked overnight with no listeners

- **WHEN** the resolver's periodic readiness lines report the exit as not
  connected and none reports it connected within the window
- **THEN** the proactive alert enters the firing state whether or not any turn
  occurred, and its summary says the exit is not UK-usable

#### Scenario: The exit recovers

- **WHEN** a readiness line subsequently reports the exit as connected
- **THEN** the proactive alert returns to the normal state at the next
  evaluation

#### Scenario: Delivery is alert state until a contact point exists

- **WHEN** either VPN rule fires and the stack has no contact point configured
- **THEN** the firing state is still visible in Grafana, and the absence of a
  notification channel is not a reason for the rule to be unprovisioned

### Requirement: The resolver emits a periodic VPN readiness line

The resolver SHALL emit one structured log line per configured interval
reporting VPN readiness — whether the exit is UK-usable, the detected country
(null when unknown) and the reason a check failed — so that the central store
holds a steady-state signal rather than only on-demand readings. The interval
SHALL be configurable and SHALL be disableable by setting it to zero, and the
emitter SHALL neither hold the process open at shutdown nor stop emitting
because one reading failed.

#### Scenario: Two intervals elapse

- **WHEN** two emitter intervals pass
- **THEN** two readiness lines have been logged, one per interval

#### Scenario: The two failure modes are distinguishable

- **WHEN** the exit is connected but scored non-UK by the BBC, versus the
  tunnel being down or the check failing
- **THEN** the emitted lines differ: a detected country is present in the
  first case and null in the second, so an operator can tell a blacklisted
  exit from a dead tunnel without another probe

#### Scenario: The emitter is disabled

- **WHEN** the configured interval is zero
- **THEN** no timer is started and no readiness lines are emitted
