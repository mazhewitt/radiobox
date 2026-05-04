## Why

Phase 3 now has enough always-on services in the VM that ad hoc `curl`, `systemctl`, and the heavyweight `deploy/satellite/verify.sh` flow are no longer a good fit for everyday runtime checks. We need a fast health-check command that answers "is this device healthy enough to use?" on the VM today and can move to the Pi later, without rerunning deep provisioning and fixture probes.

That only works if each service exposes the health indicators the checker needs. Resolver and Piper already have structured health surfaces, but wakeword still relies on indirect verifier probes and log inspection, so the change needs to add the missing indicators as part of the contract.

## What Changes

- Add a new fast health-check capability for deployed Radiobox targets that reports required service health, degraded states, and actionable failure reasons.
- Define the health-check as a runtime operator tool, distinct from `deploy/satellite/verify.sh`, which remains the deeper provisioning, isolation, and fixture verifier.
- Support the current VM target first, with the contract shaped so the same command/profile can move to the Pi when hardware is available.
- Add the missing machine-readable health indicators needed by the checker, starting with the wakeword service.
- Classify checks as required vs advisory so Tier 1-only operation, Tier 2/3 degradation, and audio-device absence can be reported clearly instead of as one undifferentiated failure.

## Capabilities

### New Capabilities
- `device-health`: fast operator-facing health check for the deployed VM now and Pi later, covering root-netns and `bbc`-netns services and producing a clear pass/degraded/fail result.

### Modified Capabilities
- `wake-word-loop`: add a machine-readable wakeword health surface so runtime readiness, device visibility, and orchestrator reachability can be checked without relying on verifier-only heuristics.

## Impact

- Affected deployment targets: laptop-managed VM now, Raspberry Pi target later.
- Affected runtime services: orchestrator, resolver, Piper, wakeword, and the VPN/browser state that gates Tier 2 and Tier 3 content paths.
- Content tiers: Tier 1 should remain distinguishable from Tier 2/3 degradation, rather than all failures collapsing into a single unhealthy result.
- Likely code areas: `deploy/` runtime tooling, `satellite/` wakeword service, and any existing health endpoint consumers or docs that describe operational checks.
- Operator workflow: adds a quick day-to-day health command while keeping `deploy/satellite/verify.sh` as the deep validation path.