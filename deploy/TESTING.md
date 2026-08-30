# Radiobox Layered Laptop Test Runbook

This runbook describes the single laptop command for the layered Radiobox suite:

```bash
make test-all
```

`make test-all` = **local + Fusion VM**. It runs stages in dependency order and exits non-zero at the first failed stage.

1. Local isolated and mocked tests
2. Developer-managed Fusion VM full audio, wake-word, and live integration tests

## Local Stage

The local stage is always first and does not contact the VM, VPN, BBC, a running resolver, live Chromium, or live audio.

It runs:

```bash
cargo test
cd resolver && npm run build
cd resolver && npm test
python3 -m unittest discover -s deploy/_lib/tests -t .
cd satellite && uv run pytest tests/ -q
cd tools/turn_audit && uv run pytest tests/ -q
bash deploy/scripts/tests/test_xvf_flash.sh
bash scripts/check-source-file-size.sh          # 800-line crossing tripwire
bash scripts/tests/test_check_source_file_size.sh
bash scripts/check_no_session_artifacts.sh      # tracked session-artifact tripwire
bash scripts/tests/test_check_no_session_artifacts.sh
```

Required local tools:

- Rust and Cargo
- Node.js and npm, with resolver dependencies installed
- Python 3

You can run only this stage with:

```bash
make test-local
```

## Resolver Live Test Gate

`cd resolver && npm test` is the offline default. It runs unit and mocked component tests only.

Live resolver integration tests are explicit:

```bash
RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=http://127.0.0.1:3000 npm run test:integration:live
```

All resolver live integration files (`tests/integration/resolver.integration.test.ts`, `tests/integration/bbc-sounds.integration.test.ts`, `tests/integration/podcast.integration.test.ts`) skip unless `RADIOBOX_LIVE_INTEGRATION=1` is set. When the flag is set, `RESOLVER_URL` is required.

Podcast live integration tests (`podcast.integration.test.ts`) verify Tier 1 RSS resolution of known podcasts ("in our time", "more or less") against real BBC RSS feeds at `podcasts.files.bbci.co.uk`. No VPN is required for Tier 1 RSS.

## Fusion VM Stage

The Fusion VM stage is developer-managed. The harness **never** starts, stops, deletes, snapshots, restores, or reconfigures the Fusion VM. It only connects to an already-running target.

By default it reads:

```bash
VM_HOST=<vm-hostname-or-ip>
VM_USER=<vm-user>
VM_PORT=22
```

The VM target must already be running and reachable over SSH before the stage begins. Missing or unreachable VM configuration is a hard precondition failure for `make test-all`.

The stage runs:

```bash
deploy/satellite/verify.sh
deploy/satellite/tests/wakeword-fixture-e2e.sh
deploy/satellite/tests/wakeword-stop-fixture-e2e.sh
deploy/satellite/tests/play-stop-fixture-e2e.sh
deploy/satellite/tests/play-stop-live-radio-fixture-e2e.sh
deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh
```

It also opens an SSH tunnel to the Fusion VM resolver and runs `podcast.integration.test.ts` (Tier 1 RSS, no VPN required).

Fusion VM prerequisites:

- an already-running Fusion Linux guest (accessible via `radiobox-vm` or `VM_HOST`)
- passwordless SSH and passwordless sudo for the configured user
- Radiobox services already provisioned on the guest by `deploy/ansible/bootstrap.yml`
- BBC/VPN credentials and BBC session state suitable for live playback
- Ollama reachable from the orchestrator
- Chromium, resolver, orchestrator, Piper, and wake-word services healthy
- audio input/output configured for the full wake-word and playback path
- UK VPN active in the VM for Tier 2 and Tier 3 tests

You can run only this stage with:

```bash
make test-vm
```

## Partial Run

To run the local stage only and skip Fusion VM full e2e:

```bash
make test-all SKIP_VM_E2E=1
```

This prints a partial-run message. A partial run validates local stages only and does not validate full audio or wake-word end-to-end behaviour. It should not be treated as the full layered suite.

## From-Scratch Deployment Validation

`make test-from-scratch-deployment` is a **separate, explicit target** that is **not part of `make test-all`**. It validates the full bootstrap path against a disposable, fresh Lima instance:

1. Creates a disposable Lima instance (`radiobox-test-from-scratch-lima`)
2. Applies `deploy/ansible/bootstrap.yml` to that instance (null audio, no real microphone)
3. Runs `verify.yml` to assert that Quadlet-managed services are healthy
4. Tears down the Lima instance on completion (success, failure, or interrupt)

**When to run it:**

Run `make test-from-scratch-deployment` before merging changes that touch any of:

- `deploy/ansible/**` (Ansible roles, playbooks, inventory)
- `deploy/vm/bootstrap_lima_vm.py`
- Quadlet unit files (`.container`, `.network`, `.volume` templates)

Fusion VM never re-bootstraps, so provisioning-only bugs must be caught here.

From-scratch prerequisites:

- `limactl`
- a local SSH public key for guest login setup
- `ansible-playbook`
- `deploy/ansible/inventory/host_vars/radiobox-vm.yml` with a real `ollama_base_url`
- SOPS-encrypted inventory or an extra-vars file supplying BBC/VPN secrets
- NordVPN/Gluetun credentials
- BBC session credentials or storage-state settings when the live BBC checks need them
- a reachable Ollama endpoint; by default the harness passes `http://host.lima.internal:11434`
- Chromium is installed and managed inside the provisioned service image

## Target Ownership Summary

- Local: no VM or live service ownership.
- Fusion VM: developer-owned, already running, never lifecycle-managed by the harness.
- From-scratch (Lima): harness-owned, disposable, torn down by the harness. Only invoked via `make test-from-scratch-deployment`.

See [../TEST_STRATEGY.md](../TEST_STRATEGY.md) for the broader testing model and layer definitions.
