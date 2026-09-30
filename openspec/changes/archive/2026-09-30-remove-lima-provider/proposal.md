## Why

The Lima provider path is dead: the daily dev VM is VMware Fusion, and the only remaining Lima consumer was the disposable-instance `make test-from-scratch-deployment` harness, which nobody ran. CLAUDE.md already defines that target as `deploy-vm` + `test-all`. Decision: `.scratch/architecture-debt-survey/11-deploy-duplication.md`, unit 11-D, flag ⚑9 (2026-09-29, Maz: "Lima is dead: delete all of it").

## What Changes

- **BREAKING (dev tooling only):** delete `radiobox-lima` from the Ansible inventory, the `VM_PROVIDER=lima` branch of `deploy/lib/remote.sh` (ssh is the only provider), `deploy/test-from-scratch.sh`, `deploy/vm/bootstrap_lima_vm.py`, `deploy/vm/VM-REQUIREMENTS.md`, `deploy/_lib/lima.py` and its tests.
- `make test-from-scratch-deployment` is repointed to `make deploy-vm` then `make test-all` against the existing Fusion dev VM, matching CLAUDE.md. It is still not invoked by `make test-all`, but now includes it.
- Docs (`deploy/TESTING.md`, `TEST_STRATEGY.md`, `README.md`, `design/DESIGN.md`, Fusion/satellite READMEs) drop Lima.

## Capabilities

### Modified Capabilities

- `test-harness`: the from-scratch target is `deploy-vm` + `test-all`; the runbook no longer describes a Lima instance.
- `resolver-packaging`: the Lima-bootstrap audio-group requirement is removed (on Fusion the SSH login user's `audio` membership is a documented manual step in `deploy/fusion/VM-REQUIREMENTS.md`; containers get `GroupAdd=audio` from the rendered Quadlets).
