## Context

Radiobox's runtime shape has already converged on Podman plus Quadlets on the target host, with Gluetun owning the `bbc` namespace and the rest of the stack split between root netns and `bbc`. What has not converged is the operator surface: `deploy/vm/`, `deploy/satellite/`, per-service `build-and-push-*` and `push-*` helpers, and the shared `resolver/.env` model all still participate in deployment.

That was an acceptable bridge while the stack was being containerised, but it is now the main source of operational complexity. The current VM already carries Gluetun, Chromium, resolver, orchestrator, Piper, and wakeword. The Pi target is meant to use the same shape later. The deployment model therefore needs to become inventory-driven and idempotent without adding more always-on infrastructure.

This change introduces three new constraints:

- Ansible becomes the canonical control plane under `deploy/ansible/`.
- Secrets move to SOPS plus `age`, decrypted only on the control machine.
- There is no registry; images are built on the laptop and shipped to targets as archives when they change.

## Goals / Non-Goals

**Goals:**

- Replace the current script-first operator workflow with a single Ansible-driven bootstrap, update, and verify path.
- Replace the shared `resolver/.env` source-of-truth model with inventory vars plus SOPS-managed secrets.
- Keep Podman plus Quadlets on-target with the same runtime service topology and network-isolation semantics.
- Preserve local image refs and avoid adding GHCR, a LAN registry, or any other always-on deployment dependency.
- Keep Lima VM creation separate from guest configuration so VM lifecycle and service deployment are no longer mixed.
- Keep `deploy/satellite/verify.sh` as the deep verification contract while making Ansible responsible for invoking it.

**Non-Goals:**

- Replacing Podman, Quadlets, or the current Gluetun-backed `bbc` namespace model.
- Moving secrets onto the NAS as a live secret service.
- Introducing Terraform, Packer, Kubernetes, or registry promotion workflows.
- Deleting every existing shell or Python helper in this change; some remain as migration aids or optional fast paths.
- Changing the content-resolution or playback behaviour of Tiers 1, 2, or 3.

## Decisions

### 1. Make Ansible the only canonical deployment interface

The canonical operator surface will live under `deploy/ansible/` with an inventory plus three playbooks: `bootstrap.yml`, `update.yml`, and `verify.yml`.

Why:

- The repo already has the runtime shape; what is missing is a unified control plane.
- Separate bootstrap, update, and verify entrypoints are easier to reason about than one large shell script with provider branches.
- Group-targeting via `--limit laptop_vms|ci_vms|pi` directly matches the desired end state.

Alternatives considered:

- Keep extending `deploy/satellite/setup.sh`: rejected because it would continue to overload one script with transport, secrets, provisioning, image shipping, and verification concerns.
- Keep per-service push helpers as the main interface: rejected because they do not scale to whole-host convergence and encourage partial drift.

### 2. Use inventory plus SOPS-managed vars instead of a shared repo-local `.env`

Non-secret defaults will live in `deploy/ansible/inventory/group_vars/` and `host_vars/`. Secrets will live in SOPS-encrypted files in the same tree and will be decrypted only on the control machine. Ansible will render `/etc/radiobox/*.env` on targets with `0640` permissions.

Why:

- `resolver/.env` currently mixes target selection, image tags, tunables, and secrets for multiple hosts.
- The actual runtime contract is already target-local env files under `/etc/radiobox/`; Ansible should become the source of truth for those files.
- SOPS plus `age` is lighter than a secret server and is sufficient for a home deployment.

Alternatives considered:

- Ansible Vault: workable, but more Ansible-specific and less pleasant for structured files. Rejected in favour of SOPS plus `age`.
- NAS-hosted live secret storage: rejected because it adds another always-on trust anchor and network dependency.

### 3. Keep the `age` private key on the laptop; use the NAS only for encrypted backup

The working `age` private key lives only on the control machine. The Synology NAS has a backup role only: it stores an encrypted backup of the key and recovery notes.

Why:

- The control plane is the laptop; targets should never need the decryption key.
- Treating the NAS as a backup location is useful without turning it into a live secret service.

Alternatives considered:

- Store the working private key on the NAS: rejected because it enlarges the attack surface and weakens the trust boundary.

### 4. Ship controller-built image archives instead of introducing a registry

The laptop builds or reuses arm64 images, exports them as archives, and Ansible copies them to targets only when the image digest or archive checksum changes. Targets load those archives into the local Podman store and keep using local image refs such as `localhost/radiobox-resolver:<tag>`.

Why:

- It preserves the existing local-image runtime contract.
- It avoids adding GHCR or a NAS registry before they are justified.
- It is enough for a small number of home targets.

Alternatives considered:

- GHCR as the canonical registry: rejected for now as unnecessary infrastructure.
- Synology-hosted registry: rejected for the same reason; it can be added later as an optimisation if archive transfer becomes painful.

### 5. Migrate the current guest provisioner into Ansible roles, not wrappers around the old scripts

The behavioural source of truth remains the current `deploy/satellite/provision-guest.sh`, but the new implementation will be Ansible roles for base packages, Podman/systemd, Gluetun/netns, env rendering, Quadlet installation, image load, and post-deploy verification.

Why:

- The existing script already encodes the required end state, but keeping it as the primary implementation would leave idempotence and host scoping opaque.
- Explicit roles make it possible to restart only affected services and to reuse the same flow across VM and Pi targets.

Alternatives considered:

- Shell out from Ansible to the current scripts: rejected as a transitional crutch that would preserve most of the current complexity.

### 6. Keep VM creation separate from service deployment

`deploy/vm/bootstrap_lima_vm.py` remains responsible for creating or refreshing the Lima guest and ensuring SSH reachability. It stops before package install, env rendering, image load, or Quadlet management.

Why:

- VM creation and host convergence are different concerns.
- The same Ansible playbooks should be able to configure any SSH-reachable guest, regardless of how it was created.

## Risks / Trade-offs

- [Image archive transfers are slower than registry pulls] → Acceptable at home scale; transfer only when digests change, and revisit a registry only if it becomes operationally painful.
- [The laptop becomes the only live decryptor] → Keep the `age` private key on the laptop, back it up in encrypted form on the NAS, and document recovery steps.
- [Transition period can leave two operator paths in play] → Mark the old scripts as migration or fast-path tools only and update docs so the Ansible path is unambiguous.
- [Role migration could subtly change guest behaviour] → Use `deploy/satellite/provision-guest.sh` and `deploy/satellite/verify.sh` as the behavioural baseline and preserve existing Quadlet and env contracts.
- [Cross-architecture image builds remain a hard prerequisite] → Keep arm64 image builds on the laptop as an explicit deployment prerequisite and fail early when a build artefact is missing.

## Migration Plan

1. Add `deploy/ansible/` with inventory, playbooks, roles, and SOPS configuration.
2. Introduce encrypted group and host vars plus rendered `/etc/radiobox/*.env` templates.
3. Port the Gluetun/netns, Quadlet, and env-generation logic from `deploy/satellite/provision-guest.sh` into Ansible roles.
4. Add image-archive build, checksum, copy, and load steps for Chromium, resolver, orchestrator, Piper, and wakeword.
5. Wire `deploy/satellite/verify.sh` into the Ansible verify flow and use it as the deep post-deploy contract.
6. Reduce `deploy/vm/bootstrap_lima_vm.py` to VM creation plus SSH reachability.
7. Demote `deploy/vm/setup.sh`, `deploy/vm/deploy_vm.py`, `deploy/satellite/setup.sh`, and the per-service `push-*` helpers to migration or fast-path status.

Rollback is straightforward: the old scripts stay available during the migration window, and the runtime contract on the target remains Podman plus Quadlets with `/etc/radiobox/*.env` files. If the Ansible flow regresses, operators can temporarily fall back to the existing helper path while the change is corrected.

## Open Questions

- Should the image-archive cache live under `target/`, `.cache/`, or another ignored path on the control machine?
- Do CI fixture VMs share one group-level secret set, or should they use a separate reduced secret file with only the credentials needed for fixture-mode verification?