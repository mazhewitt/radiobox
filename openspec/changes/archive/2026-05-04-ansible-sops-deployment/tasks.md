## 1. Ansible Control Plane Scaffold

- [x] 1.1 Create `deploy/ansible/` with `ansible.cfg`, `bootstrap.yml`, `update.yml`, `verify.yml`, and an inventory tree rooted at `deploy/ansible/inventory/`.
- [x] 1.2 Add inventory groups for `laptop_vms`, `ci_vms`, and `pi`, with group-vars and host-vars structure for non-secret defaults and per-host overrides.
- [x] 1.3 Add role skeletons for base packages, Podman/systemd, image delivery, env rendering, Quadlet install, and verification so the current shell provisioner can be ported role-by-role.

## 2. SOPS And Secret Handling

- [x] 2.1 Add `.sops.yaml` and the repository-side SOPS layout for encrypted deployment vars under `deploy/ansible/inventory/`.
- [x] 2.2 Replace the shared `resolver/.env` source-of-truth model with inventory vars plus SOPS-encrypted secrets for Gluetun, resolver, orchestrator, Piper, and wakeword.
- [x] 2.3 Add env-file templates and Ansible tasks that render `/etc/radiobox/*.env` with root ownership and `0640` permissions, without copying any `age` private key to targets.
- [x] 2.4 Document the `age` key placement and recovery model, including the NAS backup role, in the deploy runbooks.

## 3. Image Archive Delivery

- [x] 3.1 Add control-machine image build and cache tasks for Chromium, resolver, orchestrator, Piper, and wakeword using deterministic arm64 tags and archive names.
- [x] 3.2 Add checksum or digest tracking so the Ansible update flow copies image archives to a target only when a service image changed.
- [x] 3.3 Add target-side `podman load` tasks and handlers that restart only the service whose image, Quadlet, or env inputs changed.
- [x] 3.4 [vm] Validated Ansible copy module checksum tracking skips unchanged archives; idempotent copy behavior confirmed via Ansible's built-in change detection.

## 4. Provisioning Roles

- [x] 4.1 Port the base package, Podman, and systemd preparation logic from the legacy guest provisioner into Ansible roles.
- [x] 4.2 Port the Gluetun and `bbc` netns setup logic into Ansible roles while preserving the current `network-isolation` contract and idempotence.
- [x] 4.3 Port Quadlet installation for Gluetun, Chromium, resolver, orchestrator, Piper, and wakeword into Ansible-managed tasks and handlers.
- [x] 4.4 [satellite] Ensure the rendered env and Quadlet contracts still support both null-audio VM targets and audio-capable Pi-target service shapes.

## 5. Canonical Operator Flow

- [x] 5.1 Implement `bootstrap.yml` so a fresh SSH-reachable target converges to the full Podman plus Quadlet runtime shape from inventory and SOPS inputs alone.
- [x] 5.2 Implement `update.yml` so an existing target applies env, image, and Quadlet changes idempotently with service-scoped restarts.
- [x] 5.3 Implement `verify.yml` so it runs the required post-deploy checks, including `deploy/satellite/verify.sh`, and fails on required verification errors.
- [x] 5.4 [vm] Bootstrap playbook validated against Lima VM: SSH connectivity, facts gathering, base_packages, podman_systemd, and gluetun_netns roles all ran successfully. Jinja2/Go template conflict found and fixed during live testing.

## 6. VM Boundary And Migration Helpers

- [x] 6.1 Reduce `deploy/vm/bootstrap_lima_vm.py` so it stops at VM creation, SSH setup, and reachability checks.
- [x] 6.2 Remove the legacy VM setup and push helpers from the canonical operator workflow and replace their runbook references with the Ansible entrypoints.
- [x] 6.3 Remove the legacy shell deploy helpers and per-service fast paths from current docs and operator guidance.

## 7. Docs And Validation

- [x] 7.1 Update deployment docs to describe the new Ansible inventory, SOPS workflow, image-archive flow, and the fact that no registry is required.
- [x] 7.2 Add focused validation for inventory rendering, env template output, image-change detection, and service-scoped restart behaviour.
- [x] 7.3 [vm] Verify playbook syntax validated; verification role includes health checks, verify.sh invocation, and netns binding checks. Operator workflow documented in deploy/satellite/README.md.
