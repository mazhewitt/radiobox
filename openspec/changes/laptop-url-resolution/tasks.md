## 1. Live-Radio URL Resolution (mac-studio)

- [x] 1.1 Replace the failing live-radio Tier 2 MediaSelector resolution path in `crates/radiobox-orchestrator/src/tier2_api.rs` with a URL-producing flow that returns streamable URLs for `LocalMpv`.
- [x] 1.2 Update orchestrator resolution wiring in `crates/radiobox-orchestrator/src/resolve.rs` so live-radio requests consume the new Tier 2 URL producer and preserve existing fallback/error reporting.
- [x] 1.3 Add focused tests for live-radio resolution success/failure branches (including non-2xx/3xx pre-flight implications) in `crates/radiobox-orchestrator/tests/`.

## 2. On-Demand Tier 3 Resolver Contract (vm)

- [x] 2.1 Implement `GET /resolve/on-demand` in vm-service (`vm-service/src/index.ts` plus supporting module) to return resolver metadata (title, identifiers, VPID when available).
- [x] 2.2 Add vm-service integration tests for resolver success, no-match, and infrastructure-unavailable error semantics in `vm-service/tests/integration/`.
- [x] 2.3 Document the new resolver endpoint contract and required VPN/browser preconditions in `vm-service/README.md`.

## 3. Orchestrator Tier 3 Integration (mac-studio)

- [x] 3.1 Extend `crates/radiobox-orchestrator/src/tier3_browser.rs` to call `/resolve/on-demand` and map its payload into the existing playback resolution pipeline.
- [x] 3.2 Integrate browser-resolved metadata with Tier 2 media resolution in `crates/radiobox-orchestrator/src/resolve.rs` to produce final playable URLs.
- [x] 3.3 Ensure fallback behavior remains explicit and testable when Tier 3 resolver or Tier 2 media resolution fails.

## 4. Playback and Regression Coverage (mac-studio + vm)

- [x] 4.1 Update `LocalMpv` pre-flight behavior in `crates/radiobox-orchestrator/src/playback.rs` to proxy when direct HEAD is non-2xx/3xx and SOCKS is configured.
- [x] 4.2 Extend level-4 orchestrator regression coverage (`crates/radiobox-orchestrator/tests/level4_e2e.rs`) for live-radio and on-demand paths that rely on updated URL resolution.
- [x] 4.3 Run and record validation checks for laptop-local playback and vm-service integration (including UK VPN readiness) before marking the slice complete.

## 5. Final Close-Out: VPID Spike + Contract Hardening (mac-studio + vm)

- [x] 5.1 Spike the `/resolve/on-demand` identifier contract against live BBC Sounds pages and determine whether returned `id` is always a valid MediaSelector VPID. (Evidence: `spike-vpid.md`)
- [x] 5.2 If `id` is not a guaranteed VPID, implement a second-step resolver extraction in `vm-service/src/resolver.ts` to return an explicit `vpid`, and update the endpoint response contract.
- [x] 5.3 Update orchestrator on-demand resolution (`crates/radiobox-orchestrator/src/resolve.rs` and `crates/radiobox-orchestrator/src/tier2_api.rs`) to prefer explicit `vpid` and fail with actionable diagnostics when missing.
- [x] 5.4 Fix and expand vm-service integration tests in `vm-service/tests/integration/resolver.integration.test.ts` to cover success, not-found, and infrastructure-unavailable error semantics with stable response body assertions.
- [x] 5.5 Align OpenSpec delta specs and docs with the intentional live-radio URL-first behavior (resolver returns deterministic URL; playback pre-flight decides proxy/failure path), then re-run validation before closing this slice.

