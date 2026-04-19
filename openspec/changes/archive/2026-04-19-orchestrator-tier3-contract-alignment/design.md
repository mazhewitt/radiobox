## Context

Proposal 3 (`vm-service-playback-action-contract`) moved playback semantics into vm-service with dedicated `/playback/play|pause|stop|state` endpoints and a canonical playback state response. The Rust orchestrator in `crates/radiobox-orchestrator/src/tier3_browser.rs` still uses a hardcoded `/action` request for `{"role":"button","name":"Play"}`, which duplicates page-level assumptions and causes brittle errors when labels or hydration timing differ.

This change is a narrow Phase 2 integration step across two existing components:
- Mac Studio: Rust orchestrator Tier 3 client logic
- Linux VM: existing vm-service playback contract (already deployed)

No new runtime targets or infrastructure are introduced.

## Goals / Non-Goals

**Goals:**
- Align orchestrator Tier 3 live-radio fallback with vm-service playback contract by using `/playback/play`.
- Surface vm-service playback-state context in orchestrator errors for easier diagnosis.
- Keep Tier 3 behavior deterministic in tests by asserting contract usage rather than button-label assumptions.

**Non-Goals:**
- Redesign vm-service playback semantics (already delivered in Proposal 3).
- Introduce new playback verification heuristics beyond returned vm-service state (handled in later Proposal 7).
- Change VPN readiness, VM browser runtime, or deploy mechanics.

## Decisions

1. Replace direct `/action` play click with `/playback/play` in Tier 3 client.
- Rationale: vm-service is now the source of truth for state-aware play behavior (already playing, paused, hydration delay).
- Alternative considered: keep `/action` and add orchestrator retries. Rejected because it duplicates vm-service logic and reintroduces UI-coupled assumptions.

2. Treat vm-service playback response as the Tier 3 action result envelope.
- Rationale: preserves service boundary ownership; orchestrator consumes canonical state instead of inferring from locator success.
- Alternative considered: only check HTTP 200 and ignore body details. Rejected because it loses actionable diagnostics.

3. Keep implementation localized to orchestrator Tier 3 client and tests.
- Rationale: minimizes blast radius and keeps this change scoped to client alignment.
- Alternative considered: broad refactor of all Tier 3 endpoints. Rejected as unnecessary for this proposal.

## Risks / Trade-offs

- [Risk] vm-service and orchestrator response-shape drift could break deserialization. -> Mitigation: use explicit response parsing with integration-test coverage against current canonical shape.
- [Risk] Existing tests may encode older `/action` assumptions. -> Mitigation: update assertions/fixtures to target `/playback/play` and expected state fields.
- [Trade-off] Orchestrator becomes coupled to vm-service playback contract version. -> Mitigation: this is intentional and preferable to hidden coupling on BBC UI labels.

## Migration Plan

- Update orchestrator Tier 3 call site to POST `/playback/play` after navigation.
- Update any Tier 3 test fixtures/mocks to return the canonical playback response.
- Run orchestrator tests that cover Tier 3 success and failure paths.
- Rollback strategy: revert orchestrator call path to previous commit if contract incompatibility is discovered in production smoke tests.

## Open Questions

- Should orchestrator propagate the full vm-service state object verbatim in user-facing errors, or summarize selected fields only?
- Should Tier 3 fallback treat vm-service `state=loading` as immediate success, or as provisional success with follow-on verification (currently deferred to Proposal 7)?
