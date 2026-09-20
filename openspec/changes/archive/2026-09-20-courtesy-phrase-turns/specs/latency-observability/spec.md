## ADDED Requirements

### Requirement: orch.recv outcome on a successful turn is reserved for terminal non-command classifications

`orch.recv.attrs.outcome` on a span with `ok=false` records the failure kind. On a span with `ok=true` the attribute SHALL be absent for every ordinary successful turn; it MAY be present only with a value from a closed set of terminal non-command classifications, currently exactly `"courtesy"` (a bare courtesy phrase recognised before routing). Consumers that treat "an `outcome` attribute is present" as a failure signal SHALL check the value against that set first.

#### Scenario: A courtesy turn stamps outcome=courtesy on a successful recv span

- **WHEN** a turn is recognised as a bare courtesy phrase
- **THEN** its `orch.recv` span has `ok=true` and `attrs.outcome = "courtesy"`
- **AND** no `orch.tts.error` span is emitted for the turn

#### Scenario: An ordinary successful turn carries no outcome

- **WHEN** a turn is routed to a skill and completes successfully
- **THEN** its `orch.recv` span has `ok=true` and no `outcome` attribute
