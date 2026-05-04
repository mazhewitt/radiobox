## Why

Phase 3 has converged on Podman plus Quadlets as the runtime shape for the VM today and the Pi later, but the operator surface is still fragmented across `deploy/vm/`, `deploy/satellite/`, per-service push scripts, and a shared `resolver/.env` that mixes target selection, image tags, non-secret config, and secrets. For a home setup, the next step should reduce operator sprawl without adding more always-on infrastructure: one idempotent Ansible deploy path, SOPS-managed secrets, and no registry requirement.

## What Changes

- Add an Ansible-based deployment control plane with one inventory and target groups for laptop VMs, CI VMs, and the Pi.
- Add SOPS plus `age` as the secret-management contract for deployment, with encrypted group and host vars in the repo and rendered `/etc/radiobox/*.env` files on targets.
- Define image delivery with no registry: the laptop builds the arm64 images, Ansible copies image archives to targets when checksums change, targets load them locally with Podman, and only affected Quadlets restart.
- Move the guest provisioning and update behavior now implemented in `deploy/satellite/provision-guest.sh` into Ansible roles while keeping Podman and Quadlets on-target.
- Reduce `deploy/vm/bootstrap_lima_vm.py` to VM creation and SSH reachability only; remove `deploy/vm/setup.sh` and `deploy/vm/deploy_vm.py` from the primary operator workflow.
- Demote the current shell/Python deploy helpers and per-service push scripts to migration aids and optional single-service fast paths rather than the canonical interface.
- Keep `deploy/satellite/verify.sh` as the deep verification contract, but make the new deploy flow responsible for invoking the right post-deploy checks.

## Capabilities

### New Capabilities
- `deployment-automation`: inventory-driven Ansible bootstrap and update flow for VM and Pi targets, SOPS-managed secrets, idempotent env and Quadlet rendering, image-archive distribution without a registry, and post-deploy verification hooks.

### Modified Capabilities
- `network-isolation`: the provisioning contract changes from a `deploy/satellite/setup.sh`-driven workflow to an idempotent Ansible-managed deployment path while preserving the Gluetun-backed `bbc` namespace guarantees.
- `browser-control`: the Chromium runtime deployment contract changes from local `localhost/...` image tags and helper scripts to Ansible-managed image archives, Quadlet installation, and target-specific vars.
- `resolver-packaging`: resolver build, env, and deploy requirements change from `resolver/.env` plus `build-and-push` and `push-*` helpers to Ansible-managed vars, secrets, image archives, and service restarts.
- `orchestrator-packaging`: orchestrator build and deploy requirements change from the current helper-script workflow to Ansible-managed image archives, env rendering, and service restarts.
- `tts-packaging`: Piper env and deployment requirements change from `deploy/satellite/setup.sh` plus shared env-file inputs to Ansible-managed vars, secrets, and Quadlet updates.
- `wakeword-packaging`: wakeword env and deployment requirements change from `deploy/satellite/setup.sh` plus shared env-file inputs to Ansible-managed vars, secrets, and Quadlet updates.

## Impact

- Affected deployment targets: the current laptop-managed Phase 3 VM, disposable CI VMs, and the future Raspberry Pi target.
- Affected runtime services: Gluetun, Chromium, resolver, orchestrator, Piper, and wakeword; all content tiers remain in scope because the deployment model must carry the full root-netns plus `bbc`-netns stack.
- Affected operator workflows: `deploy/vm/setup.sh`, `deploy/vm/deploy_vm.py`, `deploy/satellite/setup.sh`, per-service `build-and-push-*` and `push-*` helpers, and the shared `resolver/.env` model cease to be the primary interface.
- Affected dependencies: add Ansible, SOPS, and `age`; do not add GHCR, a LAN registry, or other always-on secret infrastructure.
- Likely code and docs areas: `deploy/`, `resolver/.env*`, the Quadlet install path, deployment runbooks, and OpenSpec packaging specs that currently hard-code `localhost/...` tags, `podman save | ssh ... podman load`, and script-first operator flows.