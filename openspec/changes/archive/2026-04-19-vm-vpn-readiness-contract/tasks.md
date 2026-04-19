# Implementation Tasks: vm-vpn-readiness-contract

## 1. VM Service: VPN Readiness Endpoint (VM)

- [x] 1.1 Add helper function to query NordVPN CLI status
- [x] 1.2 Implement `/vm/vpn-readiness` GET endpoint in vm-service (Fastify)
- [x] 1.3 Add 10-second cache for VPN status to reduce CLI overhead
- [x] 1.4 Return `{ connected: bool, detected_country?: string, last_check: timestamp }`
- [x] 1.5 Handle timeout gracefully (5s timeout on NordVPN CLI call)
- [x] 1.6 Add unit tests for VPN status endpoint

## 2. Orchestrator: VPN-Gated Tier 2/3 Routing (Mac Studio)

- [x] 2.1 Add `check_vm_vpn_readiness()` function to orchestrator that calls `/vm/vpn-readiness`
- [x] 2.2 Update orchestrator's tier-routing logic to check VPN before delegating Tier 2 API calls
- [x] 2.3 Update orchestrator's tier-routing logic to check VPN before delegating Tier 3 browser automation
- [x] 2.4 Implement fallback to Tier 1 (RSS) when VPN is unavailable
- [x] 2.5 Log VPN status checks for debugging (include timestamp and result)
- [x] 2.6 Add unit tests for VPN-gated routing logic

## 3. Integration Testing

- [x] 3.1 Update Automation tests to test VPN readiness endpoint while VPN is connected
- [x] 3.2 Update Automation tests to test VPN readiness endpoint while VPN is disconnected
- [x] 3.3 Update Automation tests to test orchestrator falls back to Tier 1 when VPN is unavailable
- [x] 3.4 Update Automation tests to test orchestrator attempts Tier 2 API when VPN is available (trace requests)
- [x] 3.5 Update Automation tests to test orchestrator attempts Tier 3 browser automation when VPN is available
- [x] 3.6 Verify tier fallback chain (Tier 3 → Tier 2 → Tier 1) respects VPN readiness
- [x] 3.7 Make sure all the vm-service integration tests pass

## 4. Documentation & Deployment

- [x] 4.1 Add VPN readiness check to VM service README (expected endpoint behavior)
- [x] 4.2 Document the orchestrator's VPN-gated tier routing in DESIGN.md
- [x] 4.3 Update deploy script to ensure NordVPN CLI is available on the VM
- [x] 4.4 Verify LAN discovery is enabled in NordVPN config (`nordvpn set lan-discovery enable`)
- [x] 4.5 Create a smoke test script for post-deployment validation
