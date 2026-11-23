# Capability: Log Aggregation

## Purpose

Ship each radiobox host's full system journal off-box to a central log store on a separate host, so logs survive reboots and source-host storage loss, are attributable per host and unit, and expose structured fields for both human querying and agent-driven SQL analytics — provisioned and verified through the project's existing Ansible/Quadlet deployment model.

## Requirements

### Requirement: Off-box durable log retention

The system SHALL ship the radiobox host's system journal to a central log store on a separate host, so that logs survive both reboot of the source host and loss of the source host's local storage.

#### Scenario: Logs survive a source-host reboot

- **WHEN** a radiobox host reboots after emitting log lines
- **THEN** log lines emitted before the reboot remain queryable from the central store

#### Scenario: Logs are retained independently of source-host storage

- **WHEN** the source host's local journal is rotated, wiped, or its SD card fails
- **THEN** previously shipped log lines remain available in the central store for the configured retention window

### Requirement: Whole-host journal capture with unit attribution

The shipping agent SHALL forward the entire system journal — not only the wakeword service — and SHALL label each log stream with at least its originating host and systemd unit, so logs from any radiobox service (wakeword, orchestrator, resolver, piper, gluetun, host) are distinguishable in the central store.

#### Scenario: A non-wakeword unit's logs are queryable by unit

- **WHEN** an operator queries the central store filtered to a specific unit (e.g. the orchestrator)
- **THEN** only that unit's log lines are returned, attributed to the correct host

### Requirement: Structured fields are queryable

The central store SHALL allow operators to extract and filter on fields embedded in log lines — including wake-detection confidence and `radiobox.span/v1` JSON fields — without requiring changes to the emitting application code.

#### Scenario: Filter wake events by confidence

- **WHEN** an operator queries wake-detection log lines and extracts the confidence value
- **THEN** the operator can filter and graph events by a confidence threshold over a chosen time range

### Requirement: Agent-queryable structured analytics archive

In addition to the human-facing log store, the system SHALL persist structured event records (`radiobox.span/v1` lines) to the central host as typed, machine-queryable data, so that an automated agent can run analytical queries (e.g. group-by, aggregation, threshold bucketing) over named fields using a general query language (SQL), without parsing free text or learning a store-specific log DSL.

#### Scenario: Agent computes a confidence-band breakdown with SQL

- **WHEN** an agent queries the structured archive for wake events over a time range, grouped into confidence bands
- **THEN** it can read `wake_confidence` and related fields as typed columns and aggregate them with plain SQL, without regex-extracting values from log text

### Requirement: Bounded central retention

The central store SHALL retain shipped logs for a configured window (default ~90 days) and SHALL bound its own disk usage so it cannot exhaust the central host's storage.

#### Scenario: Logs older than the retention window are dropped

- **WHEN** a log line is older than the configured retention window
- **THEN** the central store no longer returns it and its storage is reclaimed

### Requirement: Shipping resilience without harming the source host

The shipping agent SHALL tolerate the central store being temporarily unreachable by buffering and retrying, and SHALL NOT crash the source host, fill its disk, or block other services when the central store is down.

#### Scenario: Central store temporarily unreachable

- **WHEN** the central store is unreachable for a bounded period
- **THEN** the shipping agent continues running, buffers within bounded limits, and resumes delivery once the store is reachable again — without exhausting source-host disk

### Requirement: Deployment is managed and verifiable

The shipping agent SHALL be provisioned through the project's existing Ansible/Quadlet deployment model, and deployment SHALL include a verification step that confirms logs are actually reaching the central store.

#### Scenario: Deploy verification confirms end-to-end delivery

- **WHEN** the deployment's verification step runs after provisioning the shipping agent
- **THEN** it confirms the central store is reachable and that a recent log line from the source host is queryable, failing the deploy otherwise

### Requirement: Persistent on-demand ranker failure raises a provisioned alert

The central log stack SHALL evaluate a provisioned alert rule over the shipped
orchestrator `rank_path` outcomes: over a rolling 24-hour window, the rule
SHALL fire when at least 3 LLM-branch outcomes occurred and **all** of them are
failures, where failures are `fallback_no_opinion`,
`fallback_low_confidence`, or `llm_invalid`, and LLM-branch outcomes are those
plus `llm_ranked` and `llm_none`. Outcomes that never invoke the LLM
(`deterministic_clear`, `low_confidence`) SHALL NOT count toward either side of
the ratio. The firing alert SHALL be visible to an operator at minimum as an
alert state in Grafana, delivered through the stack's existing notification
path if one is configured; this capability does not require a new notification
channel.

`fallback_no_opinion` is a **rename of `fallback_deterministic`, not a new
member** of the failure set. The two label the identical condition — the
orchestrator's Ollama call errored while at least one candidate cleared
`MIN_PLAUSIBLE` — and it remains an LLM-branch failure for this rule's purposes.
Only what the orchestrator then *does* changed (it confirms instead of
blind-playing), which is invisible to a rule that measures ranker health. The
label changed because the old name described the remedy rather than the fault,
and the remedy no longer exists. The set's cardinality, the 3-outcome floor and
the ratio are all unchanged.

The membership of both sides of this ratio SHALL remain exactly the five
`rank_path` values named above — `fallback_no_opinion`,
`fallback_low_confidence` and `llm_invalid` on the failure side,
`llm_ranked` and `llm_none` on the success side. (`deterministic_clear` and
`low_confidence` are named above only to be *excluded*, and are not members of
either side.) In particular, the reason a turn sought spoken
confirmation SHALL NOT be expressed as a `rank_path` value: `rank_path` is the
ranker-health dimension, and a turn can seek confirmation *because the ranker
picked a sound-alike* — a turn in which the ranker was demonstrably alive and
working. Relabelling such a turn would silently remove an `llm_ranked` success
from the denominator without adding it anywhere else, biasing this rule toward
firing under exactly the traffic that proves the ranker healthy. The confirmation
trigger SHALL therefore be logged as a separate, orthogonal attribute
(`confirm_trigger`) alongside an unchanged `rank_path`, and this rule SHALL NOT
read it.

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

#### Scenario: The renamed fallback label is counted exactly as its predecessor was

- **WHEN** the window contains 3 LLM-branch outcomes all logging
  `rank_path: "fallback_no_opinion"` and no LLM-branch successes
- **THEN** the alert rule fires, exactly as it did for `fallback_deterministic`
- **AND** no provisioned query, dashboard panel or fire-drill fixture still
  matches only the retired `fallback_deterministic` label

#### Scenario: A confirmation on a healthy ranker does not disturb the ratio

- **WHEN** the LLM ranker picks a candidate carrying `phonetic: true`, so the
  turn seeks spoken confirmation
- **THEN** the turn logs `rank_path: "llm_ranked"` with `confirm_trigger: "phonetic"`
- **AND** it counts toward this rule as an LLM-branch **success**, exactly as an
  auto-played `llm_ranked` turn does
- **AND** the alert rule does not read `confirm_trigger` at all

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

- **WHEN** the ranker liveness probe records degraded outcomes and no
  on-demand query has been made all day
- **THEN** the provisioned alert rule enters the firing state once its
  30-minute window holds a degraded probe and no healthy one: at the first
  evaluation after the next probe is also degraded, 15 to 20 minutes after the
  first degraded probe, without waiting for any spoken turn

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

#### Scenario: VPN alert delivery is alert state until a contact point exists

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

### Requirement: A stale NAS archive raises a provisioned alert

The central log stack SHALL provision, as code, alert rules that fire when the on-disk span archive or wake-clip corpus stops growing: the span exporter SHALL report a heartbeat to the log store every export tick carrying the age of the newest exported span, and rules SHALL fire when that heartbeat is absent for at least 1 hour, when the newest exported span is older than 36 hours, and when the Pi has logged no successful wake-clip upload for 48 hours.

#### Scenario: Exporter hung
- **WHEN** the span exporter stops producing heartbeats for at least 1 hour
- **THEN** the heartbeat-absent rule fires

#### Scenario: Exporter alive but exporting nothing
- **WHEN** heartbeats arrive but report a newest exported span older than 36 hours
- **THEN** the archive-stale rule fires

#### Scenario: Wake clips stopped arriving
- **WHEN** the Pi's wakeword service logs no successful clip upload for 48 hours
- **THEN** the wake-clips rule fires

#### Scenario: Healthy archive does not fire
- **WHEN** heartbeats arrive every tick with a recent newest-span age and clips upload daily
- **THEN** none of the three rules fire, including before the first export (age reported as -1)

#### Scenario: Exporter container reports unhealthy when its loop hangs
- **WHEN** the exporter's per-tick liveness file is older than 15 minutes
- **THEN** the container healthcheck reports unhealthy

#### Scenario: Archive-freshness alert delivery is alert state until a contact point exists
- **WHEN** any archive-freshness rule fires and the stack has no contact point configured
- **THEN** the firing state is still visible in Grafana, and the absence of a notification channel is not a reason for the rule to be unprovisioned

