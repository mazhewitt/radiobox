# asr-server spec delta: bump model from medium.en to large-v3, sentence-shaped initial prompt

## MODIFIED Requirements

### Requirement: Transcription latency budget

The server's `Transcribe` RPC warm-path duration SHALL satisfy `p50 < 1100 ms` AND `p95 < 1400 ms` measured server-side over a rolling window of ≥ 100 calls on the deployment hardware (Mac Studio M5 Ultra, 96 GB, since 2026-10-28), for typical voice-command audio (≤ 5 seconds). These bounds sit far above the measured warm p50 of **247 ms** and warm p95 of **302 ms** for `ggml-large-v3` on the M5 Ultra with the prod `initial_prompt` (100-clip human-labelled prod holdout via `eval-asr`, 2026-11-01), and above **281 ms / 345 ms** with a concurrent gemma decode loading the GPU; they sit strictly beneath the 1300/1500 ms rollback gate below. Cold-start latency (first RPC after launchd boot, including Metal kernel compilation) MAY take up to 240 seconds; subsequent restarts use the cached kernels and complete within ~5 seconds (measured on the M5 Ultra: port bound in ~0.6 s, first transcript under 1 s).

These bounds operate beneath a higher orchestrator-driven ceiling: the deployed `RADIOBOX_ASR_TIMEOUT_MS` is 3000 ms (a single shared value in `deploy/ansible/inventory/group_vars/all.yml`). The rollback gate is not the spec target — if warm p50 ever exceeds 1300 ms OR warm p95 exceeds 1500 ms, the deployment is rolled back to `ggml-medium.en` rather than relaxing the timeout. Changes to the ASR model SHALL NOT touch `RADIOBOX_ASR_TIMEOUT_MS`.

The server SHALL be given the household `initial_prompt` from `deploy/asr-vocabulary.txt`, written as example commands ("Hey Jarvis, play Radio 4. …") rather than a bare word list: whisper reads the prompt as the preceding transcript, so a sentence-shaped prompt restores the "hey jarvis" context that the satellite's 600 ms ASR preroll often clips off. Because whisper echoes the prompt into near-silent audio, no sentence in it SHALL be a command whose invention would start something or change household state that lasts (e.g. "Add 5 minutes." invented a timer; "Hey Jarvis, play the BBC World Service." turned TV clips into that command). Volume and stop examples ("Hey Jarvis, volume up.", "Hey Jarvis, set volume 7.", "Hey Jarvis, stop playing.") are the accepted exception since 2026-11-24: without them every example after the wake phrase was a "play" command and an unclear "volume up" was completed as "play …", and an invented stop or volume step is the milder failure (`.scratch/asr-initial-prompt-play-bias/01-volume-commands-heard-as-play.md`). Its final sentence SHALL be a courtesy phrase the orchestrator treats as terminal ("Thank you.").

The motivation for `ggml-large-v3` is accuracy on real household audio. On 676 labelled prod commands (`.scratch/asr-prod-corpus-eval/01-design.md`, 2026-11-01; 177 labelled by hand, 499 by Gemini agreeing with a whisper model) large-v3 with its prompt got 598 commands right, against 577 for medium.en with its sentence prompt and 416 for medium.en with the previous word-list prompt; on the hand-labelled commands large-v3 was right where medium.en was wrong 21 times against 7 (p = 0.013). Non-whisper candidates (Parakeet TDT 0.6B v2/v3 including FluidAudio on the ANE, Granite Speech 5.0 2B/470m, Moonshine, SenseVoice) all scored below medium.en. The previous bump (small.en → medium.en, 2026-07-25) is recorded in `openspec/changes/archive/2026-07-25-bump-asr-to-medium-en/`.

#### Scenario: Warm p50 stays within budget

- **WHEN** the server has handled at least 5 prior `Transcribe` calls (model + Metal kernels warm)
- **AND** a subsequent call carries 2-3 seconds of voice-command audio
- **THEN** the server-measured `dur_ms` is below 1100 ms on the typical path, with a p95 below 1400 ms

#### Scenario: Cold start tolerates Metal kernel compilation

- **WHEN** the server starts for the first time on a fresh deployment (no Metal kernel cache)
- **THEN** the bound port may take up to 240 seconds to come up while whisper.cpp compiles its Metal kernels for the model weights (worst-case upper bound; the actual cold-compile happens lazily on the first `Transcribe` RPC rather than at launchd bind, so the port is typically responsive within ~5 seconds of bind even on a fresh deploy and the kernel-compile time is paid by the first call instead)
- **AND** subsequent restarts (after launchd bootout/bootstrap with the same binary and model) reach the listening state within 5 seconds, using the cached kernels
- **AND** the deploy playbook's port wait_for is configured with a timeout generous enough to absorb the worst-case cold-compile case (300 s, set in `deploy/ansible/roles/macstudio_asr_server/tasks/health_check.yml`)
- **AND** if `wait_for` times out, the recovery is the one-commit group_vars revert to medium.en (whose weights remain on disk) followed by `make deploy-macstudio`

### Requirement: Server runs as a LaunchDaemon on Mac Studio, deployed via Ansible

The ASR server SHALL be deployed as a long-running LaunchDaemon on Mac Studio (`MazdasMacStudio`). The plist SHALL be installed at `/Library/LaunchDaemons/co.radiobox.asr-server.plist` (LaunchDaemon, NOT LaunchAgent — the Mac Studio is headless infrastructure and ASR availability MUST NOT depend on a user being logged in). The plist SHALL set `RunAtLoad=true` and `KeepAlive=true` so the service starts at boot and is restarted on crash. The plist SHALL log stdout and stderr to `/usr/local/var/log/radiobox-asr-server.{out,err}.log`. The bind address SHALL be configurable via `RADIOBOX_ASR_BIND_ADDR` (default `0.0.0.0:8645`).

Deployment SHALL be Ansible-driven via a `mac_studios` inventory group and a `macstudio_asr_server` role, invoked through `make deploy-macstudio`. The role SHALL be idempotent: re-running it with no source changes SHALL be a no-op (no service restart, no rsync). The role SHALL: (1) install the cross-built `aarch64-apple-darwin` binary at `/usr/local/bin/radiobox-asr-server`, (2) ensure the GGML model file exists at `/usr/local/var/radiobox/models/ggml-large-v3.bin` (download once, checksum-verify on every run; prior model files MAY remain on disk untouched to support a one-step rollback), (3) template the LaunchDaemon plist with `RADIOBOX_ASR_MODEL_ID=whisper.cpp/ggml-large-v3`, (4) on any change, run `launchctl bootout system/co.radiobox.asr-server` then `launchctl bootstrap system /Library/LaunchDaemons/co.radiobox.asr-server.plist`, (5) wait for the bound port to accept TCP and fail the play if it doesn't come up.

The model URL and sha256 SHALL be pinned in `deploy/ansible/inventory/group_vars/mac_studios.yml`; specifically `radiobox_asr_model_url` SHALL be `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3.bin` and `radiobox_asr_model_sha256` SHALL be the verified sha256 of the fetched file. Switching to a different GGML model SHALL be a single commit that updates `radiobox_asr_model_id`, `radiobox_asr_model_filename`, `radiobox_asr_model_url`, and `radiobox_asr_model_sha256` together. Prior model files (medium.en, small.en, base.en) SHALL remain on disk, unreferenced, so a rollback is a one-commit revert of the four group_vars.

#### Scenario: Server starts at boot and restarts on crash

- **WHEN** Mac Studio boots
- **THEN** launchd starts the ASR server within 30 seconds of the system reaching multi-user mode (note: if FileVault is enabled, this is gated on the disk being unlocked — typically by the operator SSH'ing in and providing the unlock password)
- **AND** if the server process exits non-zero, launchd restarts it within 10 seconds
- **AND** the server is listening on the configured port after restart

#### Scenario: Ansible deploy is idempotent and verifies the listener

- **WHEN** an operator runs `make deploy-macstudio`
- **THEN** the playbook installs the binary, model, and plist if any of them differ from the source-of-truth on the controller
- **AND** triggers `launchctl bootout` + `launchctl bootstrap` only when files actually changed
- **AND** waits up to 300 seconds for the bound port to accept TCP connections (the outer bound that absorbs a worst-case cold Metal kernel compile; see "Cold start tolerates Metal kernel compilation")
- **AND** exits 0 on success, non-zero with a clear error if the port did not come up
- **AND** a second consecutive run with no changes makes no service restart and reports `changed=0`

#### Scenario: Upgrade swaps binary cleanly with a brief, surfaced gap

- **WHEN** an operator runs `make deploy-macstudio` after the binary has been rebuilt
- **THEN** Ansible copies the new binary in place, then bootouts the existing service, then bootstraps the new one
- **AND** the service is back up and accepting requests within 5 seconds of the bootout
- **AND** a voice turn whose `Transcribe` call lands in that gap is not absorbed by any LLM audio fallback: under the deployed `RADIOBOX_ASR_FALLBACK=error` the orchestrator speaks the ASR-unavailable error TTS and returns 5xx (per the speech-understanding capability), and the user can retry once the service is back

#### Scenario: Model swap downloads and checksum-verifies the new weights

- **WHEN** an operator runs `make deploy-macstudio` after the model URL and sha256 have changed (e.g. medium.en → large-v3)
- **THEN** the role downloads the new `.bin` file to `/usr/local/var/radiobox/models/`, checksum-verifies it, and fails fast if the sha256 does not match
- **AND** updates the LaunchDaemon's `RADIOBOX_ASR_MODEL_PATH` and `RADIOBOX_ASR_MODEL_ID` to reflect the new model
- **AND** restarts the daemon so the new model is loaded
- **AND** leaves prior model files in place (no garbage collection) so a rollback is a one-commit revert of the group_vars
