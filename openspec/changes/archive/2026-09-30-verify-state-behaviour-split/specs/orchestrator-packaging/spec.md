## MODIFIED Requirements

### Requirement: Verifier covers orchestrator presence and reachability

The verify playbook (`make verify-*`) SHALL include probes that assert the following:
- (a) the Quadlet source is present and Quadlet-generated;
- (b) the unit is active and its loopback `/health` carries the documented body shape;
- (c) the orchestrator's `/health` endpoint is reachable from the laptop's LAN.

(a) and (b) are state checks and run in the verification role. (c) needs the control machine's vantage point and runs in `deploy/satellite/verify.sh`.

#### Scenario: Verifier passes after a successful provision

- **WHEN** the canonical deployment automation completes against the dev VM
- **AND** the operator runs `make verify-vm`
- **THEN** the probes report PASS for orchestrator Quadlet source presence
- **AND** PASS for the unit being Quadlet-sourced
- **AND** PASS for `curl -sf http://<guest-lan-ip>:8080/health` returning HTTP 200 with the documented body shape

#### Scenario: Verifier fails loudly when the orchestrator is missing

- **WHEN** the orchestrator Quadlet source is absent or the unit is inactive
- **THEN** the verifier reports the failing probe and points at `journalctl -u radiobox-orchestrator.service -n 50`
- **AND** exits non-zero
