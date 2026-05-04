## 1. Ansible Control Plane Scaffold

- [ ] 1.1 Create `deploy/ansible/` with `ansible.cfg`, `bootstrap.yml`, `update.yml`, `verify.yml`, and an inventory tree rooted at `deploy/ansible/inventory/`.
- [ ] 1.2 Add inventory groups for `laptop_vms`, `ci_vms`, and `pi`, with group-vars and host-vars structure for non-secret defaults and per-host overrides.
- [ ] 1.3 Add role skeletons for base packages, Podman/systemd, image delivery, env rendering, Quadlet install, and verification so the current shell provisioner can be ported role-by-role.

## 2. SOPS And Secret Handling

- [ ] 2.1 Add `.sops.yaml` and the repository-side SOPS layout for encrypted deployment vars under `deploy/ansible/inventory/`.
- [ ] 2.2 Replace the shared `resolver/.env` source-of-truth model with inventory vars plus SOPS-encrypted secrets for Gluetun, resolver, orchestrator, Piper, and wakeword.
- [ ] 2.3 Add env-file templates and Ansible tasks that render `/etc/radiobox/*.env` with root ownership and `0640` permissions, without copying any `age` private key to targets.
- [ ] 2.4 Document the `age` key placement and recovery model, including the NAS backup role, in the deploy runbooks.

## 3. Image Archive Delivery

- [ ] 3.1 Add control-machine image build and cache tasks for Chromium, resolver, orchestrator, Piper, and wakeword using deterministic arm64 tags and archive names.
- [ ] 3.2 Add checksum or digest tracking so the Ansible update flow copies image archives to a target only when a service image changed.
- [ ] 3.3 Add target-side `podman load` tasks and handlers that restart only the service whose image, Quadlet, or env inputs changed.
- [ ] 3.4 [vm] Validate that a second update run with unchanged images skips copy and load work and preserves unchanged service identities on the current VM target.

## 4. Provisioning Roles

- [ ] 4.1 Port the base package, Podman, and systemd preparation logic from `deploy/satellite/provision-guest.sh` into Ansible roles.
- [ ] 4.2 Port the Gluetun and `bbc` netns setup logic into Ansible roles while preserving the current `network-isolation` contract and idempotence.
- [ ] 4.3 Port Quadlet installation for Gluetun, Chromium, resolver, orchestrator, Piper, and wakeword into Ansible-managed tasks and handlers.
- [ ] 4.4 [satellite] Ensure the rendered env and Quadlet contracts still support both null-audio VM targets and audio-capable Pi-target service shapes.

## 5. Canonical Operator Flow

- [ ] 5.1 Implement `bootstrap.yml` so a fresh SSH-reachable target converges to the full Podman plus Quadlet runtime shape from inventory and SOPS inputs alone.
- [ ] 5.2 Implement `update.yml` so an existing target applies env, image, and Quadlet changes idempotently with service-scoped restarts.
- [ ] 5.3 Implement `verify.yml` so it runs the required post-deploy checks, including `deploy/satellite/verify.sh`, and fails on required verification errors.
- [ ] 5.4 [vm] Validate the bootstrap or update playbooks end-to-end against the current laptop-managed VM target.

## 6. VM Boundary And Migration Helpers

- [ ] 6.1 Reduce `deploy/vm/bootstrap_lima_vm.py` so it stops at VM creation, SSH setup, and reachability checks.
- [ ] 6.2 Remove `deploy/vm/setup.sh` and `deploy/vm/deploy_vm.py` from the canonical operator workflow and replace their runbook references with the Ansible entrypoints.
- [ ] 6.3 Demote `deploy/satellite/setup.sh`, `deploy/push-resolver.sh`, `deploy/push-orchestrator.sh`, and the per-service `build-and-push-*` helpers to migration-aid or optional fast-path status in docs and operator guidance.

## 7. Docs And Validation

- [ ] 7.1 Update deployment docs to describe the new Ansible inventory, SOPS workflow, image-archive flow, and the fact that no registry is required.
- [ ] 7.2 Add focused validation for inventory rendering, env template output, image-change detection, and service-scoped restart behaviour.
- [ ] 7.3 [vm] Run the canonical verify flow on the current VM after Ansible-driven deployment and capture the expected operator workflow in the runbooks.