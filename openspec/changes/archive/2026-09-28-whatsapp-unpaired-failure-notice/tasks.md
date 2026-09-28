## 1. Implementation

- [x] 1.1 Failing paired-check tests: 0 devices writes the sentinel; devices present removes it; probe error / no image leave it untouched; a fresh pairing flag (operator re-pair) clears it
- [x] 1.2 Paired-check maintains `WHATSAPP_UNPAIRED_SENTINEL`
- [x] 1.3 Ansible creates `/var/lib/radiobox/whatsapp-state`; orchestrator Quadlet mounts it read-only
- [x] 1.4 Failing `/say` tests: unreachable bridge + sentinel → re-pair notice; no sentinel → generic reply
- [x] 1.5 Orchestrator checks the sentinel on `BridgeError::Unreachable`, carries it through the skill round-trip, logs `whatsapp.failure`

## 2. Rollout (human)

- [x] 2.1 Deploy to the Pi and confirm the orchestrator starts with the new Volume — verified 2026-09-28: `podman inspect radiobox-orchestrator` shows `/var/lib/radiobox/whatsapp-state` mounted read-only, the host dir exists since the 2026-09-27 deploy, orchestrator healthy across two deploys
