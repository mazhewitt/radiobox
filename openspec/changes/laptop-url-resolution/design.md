## Context

`laptop-playback-e2e` introduced a selectable playback target and validated that local playback can work when a usable stream URL exists. The remaining blocker is URL production: live radio Tier 2 resolution currently returns `selectionunavailable`, and on-demand Tier 3 behavior is still shaped around browser playback controls rather than a resolver contract.

Implementation progress has exposed one unresolved assumption: the current resolver returns an `id` extracted from BBC Sounds result URLs, but it is not yet proven that this identifier is always a valid MediaSelector VPID for on-demand playback.

This change crosses Rust orchestrator code in `crates/radiobox-orchestrator/src/{resolve.rs,tier2_api.rs,tier3_browser.rs}` and Node VM service code in `vm-service/src/` for resolver endpoints. It also affects integration tests in `crates/radiobox-orchestrator/tests/` and `vm-service/tests/integration/`.

## Goals / Non-Goals

**Goals:**
- Make live-radio resolution produce streamable URLs for laptop-local playback without depending on in-browser audio playback.
- Introduce/standardize a Tier 3 resolver contract for on-demand programmes (query → programme metadata/VPID) that the orchestrator can convert into playable URLs.
- Close the identifier ambiguity with an explicit VPID spike gate and enforce a deterministic contract between vm-service and orchestrator.
- Preserve existing VPN health-gated routing semantics and explicit fallback logging.
- Keep compatibility with the current VM deployment while moving responsibilities toward the end-state architecture (browser as resolver, not player).

**Non-Goals:**
- Reworking wake-word capture, TTS, or voice-model prompting.
- Consolidating onto Pi hardware (that remains in later slices).
- Removing VM playback endpoints in this change (deprecation is handled in a later slice).

## Decisions

1. Keep tier semantics but replace failing live-radio URL producer.
- Decision: maintain Tier 2 as the first live-radio path, replacing the failing MediaSelector call with deterministic URL construction and treating resolver success as URL availability (not immediate playability).
- Rationale: preserves tier intent and unblocks host-local playback quickly, while delegating geo/proxy viability checks to playback pre-flight.
- Alternative considered: route all live radio through Tier 3 browser extraction first. Rejected because it adds browser latency/coupling for a common path.

2. Add explicit Tier 3 on-demand resolution contract in vm-service.
- Decision: define a dedicated resolver endpoint for on-demand lookup returning machine-usable metadata with an explicit VPID field. Treat URL-derived `id` as provisional until spike evidence confirms suitability.
- Rationale: removes ambiguity between programme IDs and playable VPIDs, and makes orchestrator media resolution deterministic.
- Alternative considered: continue using generic `/search` + ad-hoc parsing in orchestrator. Rejected due to brittle coupling and poor testability.

3. Update playback pre-flight semantics to match observed geo-gating behavior.
- Decision: align local playback pre-flight with observed behavior where non-success direct access should trigger SOCKS proxy fallback when configured (not only HTTP 403 cases).
- Rationale: CloudFront/BBC edge responses vary; broader non-success handling is more robust.
- Alternative considered: keep 403-only fallback. Rejected because recent diagnostics observed additional non-success statuses in adjacent paths.

4. Keep dependency surface unchanged.
- Decision: no new runtime dependencies; changes are contract and logic updates in existing Rust/Node modules.
- Rationale: keeps this change focused and low-risk for Phase 3 progression.

## Risks / Trade-offs

- [Risk] BBC endpoint behavior changes again (live URL shape or MediaSelector behavior) -> Mitigation: isolate URL-building logic behind small helpers and cover with integration tests plus clear failure messages.
- [Risk] Tier 3 resolver endpoint returns unstable metadata from evolving BBC page structure -> Mitigation: keep accessibility-tree-based extraction and version tests using fixture snapshots.
- [Risk] Resolver `id` is not always a valid MediaSelector VPID, causing on-demand resolution failures -> Mitigation: run a live spike and require explicit `vpid` in resolver responses before closing the slice.
- [Risk] VPN false-negative from `/health` blocks resolution paths during transient VM issues -> Mitigation: preserve current explicit health diagnostics and fallback logging to make operator action clear.
- [Trade-off] Introducing a new resolver endpoint increases API surface in vm-service -> Mitigation: keep payload minimal and document response contract in specs.
