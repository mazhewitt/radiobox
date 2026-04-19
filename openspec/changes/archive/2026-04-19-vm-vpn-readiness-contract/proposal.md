## Why

The orchestrator needs to know whether the VM has a UK VPN connection before attempting Tier 2 (API) or Tier 3 (browser automation) operations. Currently there is no contract defining how the VM service exposes its VPN readiness state, leading to unclear failure modes when VPN is not available. Defining this contract enables the orchestrator to make routing decisions and provide user-facing feedback about content tier availability.

## What Changes

- VM service exposes a VPN readiness endpoint that reports current VPN connection state
- Orchestrator queries VM VPN status before routing requests to Tier 2/3 operations
- When VPN is unavailable, orchestrator falls back to Tier 1 (RSS) or signals to user that geo-locked content is unavailable

## Capabilities

### New Capabilities
- `vm-vpn-readiness`: VM service endpoint exposing current VPN connection state (connected/disconnected), usable IP region if connected, and timestamp of last status check

### Modified Capabilities
- `vm-browser-automation`: Tier 3 operations now require documented VPN readiness contract — orchestrator validates VPN state before delegating browser tasks
- `vm-tier2-api-access`: Tier 2 API requests now require documented VPN readiness — orchestrator validates UK IP availability before making API calls

## Impact

- Affects: `vm-service/` (new endpoint), Rust orchestrator (new VPN check before routing)
- Deployment targets: Mac Studio VM
- Tier 3 browser automation and Tier 2 API operations depend on this contract being defined and enforced
- No breaking changes to existing APIs; VPN readiness is additive information
