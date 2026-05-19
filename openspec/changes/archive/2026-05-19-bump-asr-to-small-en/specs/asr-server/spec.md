# asr-server spec delta: bump model from base.en to small.en

## MODIFIED Requirements

### Requirement: Transcription latency budget

The server's `Transcribe` RPC warm-path duration SHALL satisfy `p50 < 500 ms` AND `p95 < 700 ms` measured server-side over a rolling window of ≥ 100 calls on the deployment hardware (Mac Studio M1 Max), for typical voice-command audio (≤ 5 seconds). These bounds give roughly 2× margin over the actual measured warm p50 of **261 ms** and warm p95 of **330 ms** for `ggml-small.en` on M1 Max (113 graded calls, 2026-05-18 — see `openspec/changes/bump-asr-to-small-en/notes.md`). The 2× margin absorbs expected variation from Metal kernel cache warmth, GPU thermal state, and Ollama co-tenancy. Cold-start latency (first RPC after launchd boot, including Metal kernel compilation for the larger small.en weights) MAY take up to 240 seconds; subsequent restarts use the cached kernels and complete within ~5 seconds.

These bounds operate beneath a higher orchestrator-driven ceiling: the deployed `RADIOBOX_ASR_TIMEOUT_MS` is 1500 ms (set in `deploy/ansible/inventory/group_vars/{pi,laptop_vms}.yml`, bumped from 500 ms on 2026-05-15 in commit 90f37c2 to absorb base.en cold-start jitter). The 1500 ms ceiling is the rollback gate, not the spec target — if warm p50 ever exceeds 1300 ms OR warm p95 exceeds 1500 ms, the deployment is rolled back to `ggml-base.en` rather than relaxing the timeout. The implementing change SHALL NOT touch `RADIOBOX_ASR_TIMEOUT_MS`.

The motivation for moving off the prior `p50 < 200 ms` bound (measured ~159 ms for base.en) is accuracy, not performance: the 2026-05-18 household activations dump showed base.en producing systematically wrong transcripts for "Hey Jarvis ..." utterances despite identical `initial_prompt` vocabulary that small.en handles correctly. Latency-tail behaviour is a known concern (base.en saw 12/39 ≈ 31% turns time out at 1500 ms under Ollama co-tenancy — interpreted as system contention, not decode-bound, since base.en's warm decode is ~159 ms). The implementing change's eval harness records p95 alongside p50 so the tail can be compared against base.en's tail. The 2026-05-18 sounds-corpus baseline (laptop → Studio, no production load) showed 0 timeouts on base.en and 0 timeouts on small.en, confirming that the production timeouts were attributable to system contention rather than per-decode budget — a separate concern not addressed by the model swap.

#### Scenario: Warm p50 stays within budget

- **WHEN** the server has handled at least 5 prior `Transcribe` calls (model + Metal kernels warm)
- **AND** a subsequent call carries 2-3 seconds of voice-command audio
- **THEN** the server-measured `dur_ms` is below 500 ms on the typical path, with a p95 below 700 ms

#### Scenario: Cold start tolerates Metal kernel compilation

- **WHEN** the server starts for the first time on a fresh deployment (no Metal kernel cache)
- **THEN** the bound port may take up to 240 seconds to come up while whisper.cpp compiles its Metal kernels for the small.en weights (worst-case upper bound; the actual cold-compile happens lazily on the first `Transcribe` RPC rather than at launchd bind, so the port is typically responsive within ~5 seconds of bind even on a fresh deploy and the kernel-compile time is paid by the first call instead — see implementation notes)
- **AND** subsequent restarts (after launchd bootout/bootstrap with the same binary and model) reach the listening state within 5 seconds, using the cached kernels
- **AND** the deploy playbook's port wait_for is configured with a timeout generous enough to absorb the worst-case cold-compile case (300 s, set in `deploy/ansible/roles/macstudio_asr_server/tasks/health_check.yml`)

### Requirement: Server runs as a LaunchDaemon on Mac Studio, deployed via Ansible

The ASR server SHALL be deployed as a long-running LaunchDaemon on Mac Studio (`MazdasMacStudio`). The plist SHALL be installed at `/Library/LaunchDaemons/co.radiobox.asr-server.plist` (LaunchDaemon, NOT LaunchAgent — the Mac Studio is headless infrastructure and ASR availability MUST NOT depend on a user being logged in). The plist SHALL set `RunAtLoad=true` and `KeepAlive=true` so the service starts at boot and is restarted on crash. The plist SHALL log stdout and stderr to `/usr/local/var/log/radiobox-asr-server.{out,err}.log`. The bind address SHALL be configurable via `RADIOBOX_ASR_BIND_ADDR` (default `0.0.0.0:8645`).

Deployment SHALL be Ansible-driven via a `mac_studios` inventory group and a `macstudio_asr_server` role, invoked through `make deploy-macstudio`. The role SHALL be idempotent: re-running it with no source changes SHALL be a no-op (no service restart, no rsync). The role SHALL: (1) install the cross-built `aarch64-apple-darwin` binary at `/usr/local/bin/radiobox-asr-server`, (2) ensure the GGML model file exists at `/usr/local/var/radiobox/models/ggml-small.en.bin` (download once, checksum-verify on every run; the prior `ggml-base.en.bin` MAY remain on disk untouched to support a one-step rollback), (3) template the LaunchDaemon plist with `RADIOBOX_ASR_MODEL_ID=whisper.cpp/ggml-small.en`, (4) on any change, run `launchctl bootout system/co.radiobox.asr-server` then `launchctl bootstrap system /Library/LaunchDaemons/co.radiobox.asr-server.plist`, (5) wait for the bound port to accept TCP and fail the play if it doesn't come up.

The model URL and sha256 SHALL be pinned in `deploy/ansible/inventory/group_vars/mac_studios.yml` alongside the existing base.en pins; specifically `radiobox_asr_model_url` SHALL be `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin` and `radiobox_asr_model_sha256` SHALL be the verified sha256 of the fetched file (recorded by the implementing change).

#### Scenario: Server starts at boot and restarts on crash

- **WHEN** Mac Studio boots
- **THEN** launchd starts the ASR server within 30 seconds of the system reaching multi-user mode (note: if FileVault is enabled, this is gated on the disk being unlocked — typically by the operator SSH'ing in and providing the unlock password)
- **AND** if the server process exits non-zero, launchd restarts it within 10 seconds
- **AND** the server is listening on the configured port after restart

#### Scenario: Ansible deploy is idempotent and verifies the listener

- **WHEN** an operator runs `make deploy-macstudio`
- **THEN** the playbook installs the binary, model, and plist if any of them differ from the source-of-truth on the controller
- **AND** triggers `launchctl bootout` + `launchctl bootstrap` only when files actually changed
- **AND** waits up to 10 seconds for the bound port to accept TCP connections
- **AND** exits 0 on success, non-zero with a clear error if the port did not come up
- **AND** a second consecutive run with no changes makes no service restart and reports `changed=0`

#### Scenario: Upgrade swaps binary cleanly without dropping in-flight requests

- **WHEN** an operator runs `make deploy-macstudio` after the binary has been rebuilt
- **THEN** Ansible copies the new binary in place, then bootouts the existing service, then bootstraps the new one
- **AND** the service is back up and accepting requests within 5 seconds of the bootout
- **AND** the orchestrator (with `RADIOBOX_ASR_FALLBACK=gemma_audio`) transparently absorbs the brief gap by falling back to gemma for any in-flight turn during the swap

#### Scenario: Model swap downloads and checksum-verifies the new weights

- **WHEN** an operator runs `make deploy-macstudio` after the model URL and sha256 have changed (e.g. base.en → small.en)
- **THEN** the role downloads the new `.bin` file to `/usr/local/var/radiobox/models/`, checksum-verifies it, and fails fast if the sha256 does not match
- **AND** updates the LaunchDaemon's `RADIOBOX_ASR_MODEL_PATH` and `RADIOBOX_ASR_MODEL_ID` to reflect the new model
- **AND** restarts the daemon so the new model is loaded
- **AND** leaves prior model files in place (no garbage collection) so a rollback is a one-commit revert of the group_vars
