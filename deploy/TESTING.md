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

## Corpus Replay Leg

`make test-all` (not `make test-local`) runs a corpus-replay leg right after the local stage. It replays the aggregator corpus (`crates/radiobox-voice/tests/fixtures/corpus_replay_nvfp4.json`) against the Ollama at `127.0.0.1:11434` and fails on either:

- **routing drift** — `ROUTING DRIFT: your change moved N rows`, with the rows; or
- **an environment change** — `ENVIRONMENT CHANGED: <old> → <new>` when the live Ollama version or model digest differs from the fixture's `meta` stamp, even if no row moved.

The fix for an environment change (or accepted drift) is a re-capture, committed with the new stamp:

```bash
RADIOBOX_CAPTURE_CORPUS_BASELINE=1 RADIOBOX_RUN_CORPUS_REPLAY=1 \
  OLLAMA_BASE_URL=http://127.0.0.1:11434 \
  cargo test -p radiobox-voice --test corpus_replay
```

Then run `make deploy-macstudio` from a clean workspace. The nightly binary (below) has the fixture compiled in, so until the Studio is redeployed it keeps comparing against the old baseline and alerts every night on the rows you just accepted.

The leg runs only on the prod Studio (`hostname -s` = `Mac-Studio`). Anywhere else it prints `SKIP corpus-replay (not on the prod Studio)`, and it also SKIPs loudly when Ollama on `127.0.0.1:11434` does not answer. `RADIOBOX_CORPUS_REPLAY=1` forces it and `RADIOBOX_CORPUS_REPLAY=0` skips it.

### Nightly replay on the Studio

Ollama upgrades happen outside commits, so the Studio also replays the corpus every night at 07:00. That is 30 minutes after the turn audit. The job is the LaunchDaemon `co.radiobox.corpus-replay`, installed by the role `deploy/ansible/roles/macstudio_corpus_replay`. The job runs as root, because macOS local-network privacy stops this ad-hoc-signed binary reaching Loki on the NAS when it runs as a user; the binary is root-owned at `/usr/local/bin/radiobox-corpus-replay`. It runs the `corpus-replay` release binary, which has the fixture embedded. The binary is built on the deploy host at deploy time. Each run pushes one line to Loki:

```
{job="corpus-replay"} drifted=<N> env_changed=<bool> ollama=<ver> digest=<short>
```

The rules in `grafana/provisioning/alerting/corpus-replay-drift.yml` alert through ntfy in two cases:

- the newest line has `drifted > 0`;
- no line has arrived in 36 h.

`env_changed=true` with `drifted=0` does **not** alert, so the phone stays quiet. The next `make test-all` reports the stamp change. The drift rule reads only `drifted` from each line, so a clean run resolves it even when its `ollama=`/`digest=` differ from the drifted line's (an Ollama rollback, or a re-capture).

After a re-capture is committed, redeploy the Studio (`make deploy-macstudio`, from a clean workspace) so the binary embeds the new baseline; otherwise the nightly run keeps reporting the accepted rows as drift. Build the binary locally with `cargo build -p radiobox-voice --release --bin corpus-replay`.

## Partial Run

To run the local stage only and skip Fusion VM full e2e:

```bash
make test-all SKIP_VM_E2E=1
```

This prints a partial-run message. A partial run validates local stages only and does not validate full audio or wake-word end-to-end behaviour. It should not be treated as the full layered suite.

## From-Scratch Deployment Validation

`make test-from-scratch-deployment` is a **separate, explicit target** that is **not part of `make test-all`**. It is `make deploy-vm` followed by `make test-all` against the existing Fusion dev VM (the deploy re-applies `update.yml`, or `bootstrap.yml` on a fresh guest).

**When to run it:**

Run it only for structural bootstrap changes to `update.yml`. Skip it for value-only `group_vars`/`host_vars` and existing-unit/`.env.j2` tweaks — `update.yml` re-applies those every deploy.

## Target Ownership Summary

- Local: no VM or live service ownership.
- Fusion VM: developer-owned, already running, never lifecycle-managed by the harness.

See [../TEST_STRATEGY.md](../TEST_STRATEGY.md) for the broader testing model and layer definitions.
