## Context

Currently the VM service has no mechanism to report its VPN connection state to the orchestrator. When VPN is unavailable, requests to Tier 2 APIs or Tier 3 browser automation fail opaquely. The orchestrator has no way to know whether a failure is due to missing VPN, network issues, or service unavailability. This design establishes a simple VPN readiness check that the orchestrator can poll to make routing decisions.

The VM runs on Mac Studio with NordVPN. When LAN discovery is enabled, SSH/rsync remain accessible even after VPN connection. The orchestrator on Mac Studio can reliably reach the VM service.

## Goals / Non-Goals

**Goals:**
- VM service provides a synchronous endpoint that reports current VPN connection state
- Orchestrator uses this information to decide whether to attempt Tier 2 or Tier 3 operations
- Contract is versioned and extensible (can add more metadata in future)
- Minimal latency (<100ms) to avoid blocking orchestrator request routing

**Non-Goals:**
- VPN connection management (on-demand connection, auto-reconnect) — VM admin handles this
- Detection of VPN leaks or validation of IP geolocation
- Caching or TTL for VPN status — always report current state

## Decisions

**1. Synchronous HTTP endpoint vs. event-driven notifications**
- **Decision**: Synchronous HTTP GET endpoint on the VM service
- **Rationale**: Orchestrator is request-driven (handles voice commands); pulling VPN status is simpler than setting up event subscriptions. Low latency (local LAN). No state management needed on orchestrator side.
- **Alternative**: Publish VPN status changes to a message queue (NATS, Redis pub/sub). Too much infrastructure for a simple status check; harder to debug.

**2. VPN status format**
- **Decision**: Return JSON with `connected: bool`, `last_check: timestamp`, and optional `detected_country: string`
- **Rationale**: Boolean is sufficient for routing decisions; timestamp helps orchestrator detect stale checks; country code is informational (for logging/debugging).
- **Alternative**: Return only boolean. Less useful for debugging if VPN silently disconnects between checks.

**3. Endpoint location**
- **Decision**: New endpoint at `GET /vm/vpn-readiness` on the vm-service (Fastify)
- **Rationale**: Prefixes VPN check under a `/vm/` namespace to separate it from browser/audio endpoints. Follows REST conventions.

**4. How to detect VPN state**
- **Decision**: Query the NordVPN CLI (`nordvpn status`) from Node.js; cache result with 10s TTL
- **Rationale**: NordVPN CLI is already present on the VM. Avoids external API calls. 10s cache prevents hammering NordVPN CLI on every request while staying responsive to reconnects.
- **Alternative**: Check IP address against a GeoIP database every request. Adds external dependency, higher latency, less reliable.

## Risks / Trade-offs

- **Risk**: NordVPN CLI not available or hangs. **Mitigation**: Set a timeout (5s) on the CLI call; return `{connected: false, reason: "check_timeout"}` if it hangs.
- **Risk**: Orchestrator polls VPN status too frequently during burst operations. **Mitigation**: Orchestrator batches Tier 2/3 checks; vm-service caches VPN state with 10s TTL.
- **Risk**: VPN disconnects between orchestrator's check and actual request. **Mitigation**: Orchestrator retries Tier 2/3 operations on network failures; user hears "content unavailable" rather than silent failure.
- **Trade-off**: Simple boolean status vs. richer metadata. Chosen simple for Phase 2; can extend later if needed.

## Migration Plan

1. Add `vpn-readiness` endpoint to vm-service in Phase 2
2. Update orchestrator to query VPN status before routing Tier 2/3 requests
3. Fallback to Tier 1 when VPN unavailable (no breaking change to existing workflows)
4. Tested by enabling/disabling VPN on VM and verifying orchestrator routing changes
