# Radiobox Layered Laptop Test Runbook

This runbook describes the single laptop command for the layered Radiobox suite:

```bash
make test-all
```

The command runs stages in dependency order:

1. Local isolated and mocked tests
2. Disposable Lima live integration tests
3. Developer-managed UTM full audio and wake-word end-to-end tests

The command exits non-zero at the first failed stage.

## Local Stage

The local stage is always first and does not contact Lima, UTM, VPN, BBC, a running resolver, live Chromium, or live audio.

It runs:

```bash
cargo test
cd resolver && npm run build
cd resolver && npm test
python3 -m unittest discover -s deploy/_lib/tests -t .
python3 -m unittest discover -s deploy/vm/tests -t deploy/vm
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

Podcast live integration tests (`podcast.integration.test.ts`) verify Tier 1 RSS resolution of known podcasts ("in our time", "more or less") against real BBC RSS feeds at `podcasts.files.bbci.co.uk`. No VPN is required for Tier 1 RSS; the Lima guest only needs network access to the BBC podcast CDN.

## Lima Stage

The Lima stage is disposable and harness-owned. By default it uses:

```bash
LIMA_INSTANCE_NAME=radiobox-test-harness-lima
LIMA_ENV_FILE=resolver/.env.lima
LIMA_VM_USER=ubuntu
LIMA_VM_TYPE=vz
```

The harness creates or starts that dedicated instance, provisions Radiobox services, runs live checks that do not require real audio, and then stops and deletes the dedicated Lima instance. Cleanup runs on success, failure, and interrupt.

The cleanup guard only targets test-named Lima instances such as `radiobox-test-*`, `radiobox-lima-test-*`, or `radiobox-test-harness-lima`. It will refuse an arbitrary instance name unless `ALLOW_CUSTOM_LIMA_CLEANUP=1` is set.

For fast dev iteration that still hits every e2e layer, use:

```bash
make test-iter                              # reuse VM + all images, skip UTM
make test-iter REBUILD=resolver             # rebuild only the resolver image
make test-iter REBUILD=resolver,orchestrator
make test-iter REBUILD=all                  # rebuild every service image (incl. chromium)
```

`test-iter` sets `LIMA_KEEP_INSTANCE=1`, defaults `LIMA_REBUILD_IMAGES` to empty (everything cached is kept), and sets `SKIP_UTM_E2E=1`. The local stage and the full Lima setup-and-verify pipeline still run, so changing code without setting `REBUILD=` will run against stale images — explicit is the contract.

`make test-all` remains the from-scratch gate: it tears down and re-provisions Lima from a clean Debian image, rebuilds the four Radiobox service images by default, and runs UTM. Use it before merging or when validating bootstrap/provisioning changes.

`LIMA_KEEP_INSTANCE=1` can also be passed manually to any other target:

```bash
LIMA_KEEP_INSTANCE=1 make test-lima
```

With `LIMA_KEEP_INSTANCE=1` set, the harness reuses the same Lima VM on the next run and installs the current Radiobox software over the existing guest. Service images are built by Podman inside the Lima guest, so this path does not depend on the separate host Podman machine staying up. Omit the flag for the default disposable behaviour, or delete the test instance manually when you want a completely fresh guest.

`LIMA_REBUILD_IMAGES` controls forced rebuilds. `make test-all` defaults it to `resolver,orchestrator,piper,wakeword`; `make test-iter` defaults it to empty. Either way, set the variable explicitly to a comma-separated list (or `all`) to override.

Before starting a Lima run, the harness checks for stale listeners left behind by a forcibly killed previous run. It clears only forwarders that match the dedicated Lima test instance or its SSH config, including the resolver live-test tunnel (`LIMA_RESOLVER_HOST_PORT`, default `13000`) and static Lima forwards (`LIMA_STATIC_FORWARD_PORTS`, default `3000,8080,9222`). If one of those ports is held by an unrelated process, the harness fails with the pid and command instead of killing it. Set `LIMA_CLEAR_STALE_FORWARDERS=0` to disable this preflight.

`LIMA_VM_MEMORY_GIB` controls the Lima VM memory; default is 8 GiB. Building the chromium image is memory-heavy and can be OOM-killed below that. Bump higher for large parallel builds; lower at your own risk.

Lima prerequisites:

- `limactl`
- a local SSH public key for guest login setup
- guest `podman`; the harness installs it in Lima when missing and uses it to build service images inside the guest
- `resolver/.env.lima` containing BBC/VPN settings and any image tag overrides
- NordVPN/Gluetun credentials, either `NORDLYNX_CREDENTIALS` or `GLUETUN_WIREGUARD_PRIVATE_KEY`
- BBC session credentials or storage-state settings when the live BBC checks need them
- a reachable Ollama endpoint; by default `setup-lima.sh` uses direct host access via `host.lima.internal`
- Chromium is installed and managed inside the provisioned service image
- null-audio Lima hosts are acceptable; set `LIMA_AUDIO_DEVICE=''` to omit Lima audio device configuration when needed
- real microphone/speaker validation is reserved for UTM

You can run only this stage with:

```bash
make test-lima
```

## UTM Stage

The UTM stage is developer-managed. The harness never starts, stops, deletes, snapshots, restores, or reconfigures the UTM VM. It only connects to an already-running target through the existing remote/deploy variables.

By default it reads:

```bash
UTM_ENV_FILE=resolver/.env
VM_PROVIDER=ssh
VM_HOST=<utm-ip-or-hostname>
VM_USER=<utm-user>
VM_DEPLOY_PATH=<optional-guest-deploy-path>
```

The UTM target must already be running and reachable over SSH before the stage begins. Missing or unreachable UTM configuration is a hard precondition failure for `make test-all`.

The stage runs:

```bash
deploy/satellite/tests/wakeword-fixture-e2e.sh
deploy/satellite/tests/wakeword-stop-fixture-e2e.sh
deploy/satellite/tests/play-stop-fixture-e2e.sh
```

UTM prerequisites:

- an already-running UTM Linux guest
- passwordless SSH and passwordless sudo for the configured user
- Radiobox satellite services already provisioned on the guest
- BBC/VPN credentials and BBC session state suitable for live playback
- Ollama reachable from the orchestrator
- Chromium, resolver, orchestrator, Piper, and wake-word services healthy
- audio input/output configured for the full wake-word and playback path

You can run only this stage with:

```bash
make test-utm
```

## Partial Run

For a local plus Lima run that intentionally skips UTM full e2e:

```bash
make test-all SKIP_UTM_E2E=1
```

This prints a partial-run message. A partial run does not validate full audio or wake-word end-to-end behaviour and should not be treated as the full layered suite.

## Target Ownership Summary

- Local: no VM or live service ownership.
- Lima: disposable, harness-owned, and torn down by the harness.
- UTM: developer-owned, already running, and never lifecycle-managed by the harness.

See [../TEST_STRATEGY.md](../TEST_STRATEGY.md) for the broader testing model and layer definitions.
