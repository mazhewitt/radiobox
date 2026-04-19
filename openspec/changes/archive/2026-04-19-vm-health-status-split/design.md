## Context

The vm-service `/status` endpoint (in `vm-service/src/index.ts`) currently returns a monolithic response mixing:
- VPN connectivity (from `/vm/vpn-readiness` bridge)
- Browser process state (Playwright context alive, binary running)
- Browser application state (authenticated, current URL, page title)
- Playback state (playing, paused, stopped, with `currentTime`, `duration`)

Callers (the orchestrator) cannot distinguish between a VPN failure, a browser crash, and a playback error without parsing the full response. The proposal splits this into two endpoints to align with the distinct concerns they represent and enable better failure handling during Phase 2.

## Goals / Non-Goals

**Goals:**
- Establish `/health` as the lightweight infrastructure-readiness endpoint (VPN up, browser process running)
- Establish `/status` as the application-state endpoint (authenticated, current page, playback state)
- Allow orchestrator to reason about failures: "VPN down" vs. "need to re-authenticate" vs. "playback stopped"
- Maintain single browser process and single VPN connection (no architectural change; just endpoint split)

**Non-Goals:**
- Add new monitoring or instrumentation
- Change VPN check frequency or caching strategy beyond what's already in `vm-vpn-readiness`
- Alter browser lifecycle management
- Support multiple concurrent browser contexts (still single-browser design)

## Decisions

**Decision: `/health` includes only VPN and browser process readiness**

The `/health` endpoint reports:
- `vpn.connected: bool` — is VPN active and to a UK server
- `vpn.detected_country: string | null` — ISO country code when connected
- `vpn.last_check: ISO8601` — when VPN status was last verified
- `vpn.reason?: "check_timeout" | "check_failed"` — surfaces degraded VPN-check conditions so operators can distinguish "disconnected" from "we couldn't tell"
- `browser.running: bool` — is the Playwright browser context active
- `browser.reason?: string` — optional diagnostic when `running` is false

Rationale: These are infrastructure checks that don't change frequently and can be cached (~10s TTL). The orchestrator calls `/health` before delegating any browser operation, so it should be fast and cache-friendly.

**Decision: no `browser.binary` field**

An earlier iteration included `browser.binary: { path, version }`. Nothing consumes those fields — deploy's smoke test doesn't assert on them, the orchestrator doesn't branch on them, and the values are visible in the service log at startup. Removed to keep the payload tight.

Alternatives considered: (1) Include playback state in health — rejected because playback state is volatile and requires page evaluation; (2) Return a health score (0-100) — rejected because enumeration is clearer for orchestrator logic.

**Decision: remove `/vm/vpn-readiness` rather than keep it as a shim**

The earlier `/vm/vpn-readiness` endpoint overlaps entirely with `/health.vpn.*`. Keeping it alive alongside `/health` created two near-duplicate shapes in the Rust orchestrator (`ServiceHealth.vpn` + `VmVpnReadiness`) and two pieces of mock wiring in the integration tests. There are no production consumers of vm-service yet (Phase 2), so the shim was pure cost. The endpoint, the `check_vm_vpn_readiness` function, and the `VmVpnReadiness` struct are all deleted; the `vm-vpn-readiness` capability spec is removed.

**Decision: `/status` includes application state and playback, not infrastructure**

The `/status` endpoint reports:
- `session.authenticated: bool` — BBC ID is logged in
- `session.email: string | null` — authenticated email, if applicable
- `page.url: string` — current page URL (if any)
- `page.title: string` — current page title
- `playback: object` — canonical playback state (`state`, `mediaTime`, `duration`, `source`)

Rationale: These fields change on page navigation, login, and playback actions. Callers often need these together (e.g., to decide whether to pause before navigating). Keeping them separate from slow infrastructure checks improves responsiveness.

Alternatives considered: (1) Keep single `/status` and add fields — rejected because it perpetuates the conflation; (2) Move playback to `/playback/state` only — rejected because callers want the full page context with one request.

**Decision: Both endpoints are synchronous, non-blocking**

Neither `/health` nor `/status` blocks on real-time operations. `/health` returns cached VPN status (2-second TTL); `/status` evaluates playback state synchronously via Playwright without waiting for network or media load.

Rationale: The orchestrator must never block on health checks. Cached VPN status is sufficient for routing decisions (fall back to Tier 1 if VPN is stale).

**Decision: Response shape includes timestamps for cache validity**

Both endpoints include a `last_check` or `checked_at` timestamp so callers can judge staleness.

Rationale: Allows orchestrator to decide whether to retry if cache is beyond acceptable age.

## Risks / Trade-offs

**[Risk] Orchestrator must make two requests to get the full picture**
→ **Mitigation**: Most orchestrator flows only need one endpoint. `/health` is checked once before browser operations; `/status` is checked only after successful browser command. Caching at orchestrator level can reduce round trips.

**[Risk] VPN status cache becomes stale during long playback sessions**
→ **Mitigation**: Include `last_check` timestamp. Orchestrator can re-check health before Tier 2 or Tier 3 operations if timestamp exceeds threshold (e.g., >30s old).

**[Risk] Breaking change: existing clients calling `/status` will lose infrastructure fields**
→ **Mitigation**: No production consumers of vm-service yet (Phase 2). Clean break with spec migration. Orchestrator is the only consumer and will be updated as part of this change.

**[Risk] Playback state requires page evaluation; could be slow or fail**
→ **Mitigation**: If the playback probe throws, `/status` returns `playback: { state: "error", error: "..." }` — NOT a silent `idle`. Silent-idle was explicitly rejected because it disguised real browser errors (the failure mode the split was meant to expose).

**[Risk] `/status` called when the browser process is down**
→ **Mitigation**: `/status` returns HTTP 503 with an `error` body when `getPage()` fails. Callers are directed to `/health` for the infrastructure read.

## Migration Plan

1. **Implement `/health` endpoint in vm-service** (vm-service/src/routes/health.ts)
   - Query VPN status (via existing `vm-vpn-readiness` logic or direct check)
   - Poll browser process state
   - Return shape as defined above
   - Add 2-second in-memory cache

2. **Refactor `/status` endpoint in vm-service** (vm-service/src/routes/status.ts)
   - Remove VPN and browser process fields
   - Keep page and playback fields
   - Refactor to call existing playback-state evaluation logic

3. **Update browser-control spec** (openspec/specs/browser-control/spec.md)
   - Split "Report service and playback status" requirement into two:
     - "Report service infrastructure health" (new `/health`)
     - "Report browser application state and playback" (refactored `/status`)
   - Define response shapes and error cases

4. **Update orchestrator health-check logic** (crates/orchestrator/src/vm_health.rs or similar)
   - Call `/health` before delegating browser operations
   - Fall back to Tier 1 if VPN is down or browser is not running
   - Cache results with appropriate TTL

5. **No breaking changes to public APIs** — `/health` and `/status` are internal vm-service endpoints. The orchestrator is the only consumer and will be updated as part of this change.

## Open Questions

- Should `/health` include browser memory usage or CPU? (Proposal: no; keep it lightweight)
- What HTTP status codes for degraded health? (Resolved: always 200 OK on `/health` — the payload carries state; only transport failures yield non-2xx. `/status` returns 503 only when the browser is structurally unavailable.)
