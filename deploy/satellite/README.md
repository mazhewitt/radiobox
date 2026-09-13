# deploy/satellite

## Canonical deploy workflow (Ansible)

The canonical operator surface is now under `deploy/ansible/`. From the repo root:

```bash
# 1. Create or refresh the Lima VM (stops at SSH reachability)
PYTHONPATH=. python3 deploy/vm/bootstrap_lima_vm.py

# 2. Bootstrap the full Radiobox stack onto the VM
ansible-playbook deploy/ansible/bootstrap.yml --limit laptop_vms

# 3. Update an already-provisioned target (idempotent, service-scoped)
ansible-playbook deploy/ansible/update.yml --limit laptop_vms

# 4. Fast runtime health check for the normal dev loop
VM_PROVIDER=lima VM_INSTANCE_NAME=<instance> bash deploy/satellite/health-check.sh

# 5. Deep verification when you need the regression contract
ansible-playbook deploy/ansible/verify.yml --limit laptop_vms
```

### What Ansible does

- Reads configuration from `deploy/ansible/inventory/` (group vars, host vars, SOPS-encrypted secrets).
- Renders `/etc/radiobox/*.env` on the target with root ownership and `0640` permissions.
- Builds arm64 container images on the control machine, exports them as archives, and copies them to the target only when changed (no registry required).
- Installs Podman Quadlet units for Gluetun, Chromium, resolver, orchestrator, Piper, and wakeword.
- Enables and health-checks all services in dependency order.
- Leaves `deploy/satellite/verify.sh` as the deep verification contract for explicit regression checks.

### Secrets (SOPS + age)

Secrets are stored in SOPS-encrypted files under `deploy/ansible/inventory/`. Decryption happens only on the control machine. No `age` private key is ever copied to targets.

See `.sops.yaml` for key generation and encryption instructions.

### Gluetun image exception

Gluetun (`ghcr.io/qdm12/gluetun`) is the one explicit exception to the controller-built archive model. It is pulled from a public registry on the target because it is an upstream image we tag locally but do not rebuild.

### Ollama endpoint

The orchestrator requires a real Ollama LAN endpoint. Set `ollama_base_url` in `deploy/ansible/inventory/host_vars/radiobox-vm.yml` before bootstrapping. The playbooks will fail fast if the placeholder is still present.

---

## Validation surface

### Fast runtime health check

```bash
bash deploy/satellite/health-check.sh
bash deploy/satellite/health-check.sh --json    # machine-readable
```

Exit codes: `0=healthy`, `1=degraded`, `2=failed`.

### Image delivery

Image delivery is now owned by the Ansible `image_delivery` role. Per-service push helpers are no longer part of the supported operator workflow.

### Deep verification

```bash
bash deploy/satellite/verify.sh
```

Run when you need the slower regression surface, such as after VPN/network changes, provisioning role changes, restart recovery work, or before declaring a deployment candidate good. The normal code-change loop should deploy/update, run `health-check.sh`, and then run only the targeted fixture or live test you are working on.

### Manual idempotency check

```bash
bash deploy/satellite/tests/idempotency.sh
```

Runs `deploy/ansible/update.yml` twice and expects the second pass to reach a `changed=0` recap.

---

## Quadlets

The Jinja2 templates in `deploy/ansible/roles/quadlet_install/templates/*.container.j2` (plus the `.volume.j2` / `.network.j2` units beside them) are the **only** Quadlet source. The `quadlet_install` role renders them into `/etc/containers/systemd/` on every deploy; there is no other copy of these units anywhere in the repository, and `make test-local` fails if one appears (`scripts/check_single_quadlet_source.sh`). To change a deployed unit, edit its template and run the deploy — an edit anywhere else ships nothing.

Do not hand-edit generated unit files under `/run/systemd/generator/`.

---

## Health check conditions

### Healthy
All required capabilities are available:
- Gluetun: service active, VPN tunnel established, kill-switch enabled
- Orchestrator: `/health` responds with valid JSON
- Resolver: `/health` responds with valid JSON
- Piper: `/health` responds with `ready: true`
- Wakeword: `/health` responds with valid JSON

### Degraded
Services are reachable but some capabilities are unavailable. See `deploy/satellite/health-check.sh` for detailed degradation conditions.

### Failed
A required service or endpoint is unavailable.

### Skipped
Checks that are intentionally skipped (e.g., ALSA-only checks on null-audio hosts).

---

## E2E diagnostics (shell path)

```bash
bash deploy/satellite/tests/play-stop-fixture-e2e.sh
bash deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh
bash deploy/satellite/tests/wake-stop-live-e2e.sh
bash deploy/satellite/tests/wake-search-live-radio-resume-e2e.sh
bash deploy/satellite/tests/wakeword-fixture-e2e.sh
bash deploy/satellite/tests/wakeword-stop-fixture-e2e.sh
```

---

## Laptop-side SOCKS forward

1. Start the guest-side bridge (handled by Ansible bootstrap).
2. Open the SSH local forward from the laptop:

```bash
ssh -L 1080:localhost:1080 -N "$VM_USER@$VM_HOST" -p "${VM_PORT:-22}"
```

3. Leave `SOCKS_PROXY=socks5://localhost:1080` unchanged for LocalMpv and Tier 2 probes.
