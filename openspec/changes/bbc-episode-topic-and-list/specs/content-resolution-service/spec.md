## ADDED Requirements

### Requirement: Orchestrator-facing response shapes are pinned by resolver-generated contract fixtures

For every orchestrator-facing route — `GET /programmes/:programme_id/episodes` (plain, with `edition_of`, with `limit`), `POST /play` (live radio, tier 1), `POST /play/chosen` (tier 1 by pid, tier 3), `GET /state` (idle, playing on-demand, playing live, paused), `POST /resolve/candidates`, `POST /resolve/chosen`, and the typed error envelopes (`unknown_entity`, `upstream_bad`, `validation`) — the resolver's own test suite SHALL run the real route handler against fixed inputs and write the response body it emits to a version-controlled contract file, one file per case, shared with the orchestrator. A change to a route's emitted shape SHALL fail the resolver's tests until the contract file is deliberately regenerated. The orchestrator's tests SHALL build their resolver stubs for those routes from the same contract files, and SHALL fail when a contract file carries a field the orchestrator's typed model does not know, or lacks one the orchestrator requires. The contract files are the single record of the wire shape; the two services' hand-written expectations SHALL NOT diverge from them.

#### Scenario: A resolver shape change fails the resolver's tests first

- **WHEN** a developer changes the `POST /play/chosen` handler so the body no longer carries `episode_pid`
- **THEN** the resolver's contract test fails on the mismatch against the `play-chosen/tier1-by-pid` contract file
- **AND** the failure is visible before any orchestrator test or deploy runs

#### Scenario: The orchestrator's stubs replay the resolver's own bodies

- **WHEN** an orchestrator test stubs `POST /play/chosen` for a tier 1 episode
- **THEN** the stub body is loaded from the `play-chosen/tier1-by-pid` contract file, not typed inline
- **AND** the orchestrator's memory of the playing episode is populated from exactly the fields the resolver emits

#### Scenario: A field one side does not know is a test failure

- **WHEN** a contract file gains a field the orchestrator's model of that route does not declare (or loses one it requires)
- **THEN** the orchestrator's contract-conformance test fails naming the route, the case and the field
