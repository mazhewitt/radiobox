# asr-server Specification

## Purpose
TBD - created by archiving change whisper-asr-server. Update Purpose after archive.
## Requirements
### Requirement: ASR server exposes a one-shot Transcribe gRPC RPC

The Mac Studio SHALL host a gRPC service `radiobox.asr.v1.Asr` exposing one RPC: `Transcribe(TranscribeRequest) returns (TranscribeResponse)`. The request SHALL carry the raw WAV bytes (16 kHz, mono, 16-bit PCM) of a single post-wake utterance. The response SHALL carry the transcribed text plus per-call diagnostics.

The protobuf schema SHALL be:

```protobuf
service Asr {
  rpc Transcribe(TranscribeRequest) returns (TranscribeResponse);
}

message TranscribeRequest {
  bytes audio_wav = 1;       // 16kHz mono 16-bit PCM, complete WAV including header
  string turn_id = 2;        // X-Radiobox-Turn UUID for tracing; empty string allowed
}

message TranscribeResponse {
  string transcript = 1;     // lowercased, leading/trailing whitespace stripped
  uint32 dur_ms = 2;         // wall-clock from RPC entry to RPC exit, server-measured
  string model_id = 3;       // e.g. "whisper-mlx/base.en"
}
```

#### Scenario: Server returns a transcript for a valid WAV

- **WHEN** a client calls `Transcribe` with the bytes of a 2-second 16 kHz mono WAV saying "play radio four"
- **THEN** the server responds with `transcript` containing "play radio four" (case-insensitive substring match)
- **AND** `dur_ms` is populated with the server-measured wall-clock duration in milliseconds
- **AND** `model_id` is non-empty and identifies the loaded model

#### Scenario: Server rejects unsupported audio formats

- **WHEN** a client calls `Transcribe` with bytes that are not a valid 16 kHz mono 16-bit PCM WAV (e.g. MP3, 48 kHz audio, malformed header)
- **THEN** the server returns a gRPC status `INVALID_ARGUMENT` with a message naming the expected format
- **AND** does not crash or hold the model busy

### Requirement: Transcription latency budget

The server's `Transcribe` RPC warm-path duration SHALL satisfy `p50 < 1100 ms` AND `p95 < 1400 ms` measured server-side over a rolling window of ≥ 100 calls on the deployment hardware (Mac Studio M1 Max), for typical voice-command audio (≤ 5 seconds). These bounds sit with margin above the measured warm p50 of **574 ms** and warm p95 of **666 ms** for `ggml-medium.en` on M1 Max (prod binary + prod vocab `initial_prompt`, 2026-07-24 30-clip household corpus via `eval-asr`, measured 2026-07-25), and strictly beneath the unchanged 1300/1500 ms rollback gate below. The margin absorbs expected variation from Metal kernel cache warmth, GPU thermal state, and Ollama co-tenancy. Cold-start latency (first RPC after launchd boot, including Metal kernel compilation for the larger medium.en weights) MAY take up to 240 seconds; subsequent restarts use the cached kernels and complete within ~5 seconds.

These bounds operate beneath a higher orchestrator-driven ceiling: the deployed `RADIOBOX_ASR_TIMEOUT_MS` is 1500 ms (set in `deploy/ansible/inventory/group_vars/{pi,laptop_vms}.yml`). The 1500 ms ceiling is the rollback gate, not the spec target — if warm p50 ever exceeds 1300 ms OR warm p95 exceeds 1500 ms, the deployment is rolled back to `ggml-small.en` rather than relaxing the timeout. Changes to the ASR model SHALL NOT touch `RADIOBOX_ASR_TIMEOUT_MS`.

The motivation for moving off the prior `p50 < 500 ms` / `p95 < 700 ms` bound (measured for `ggml-small.en`: warm p50 311 ms, warm p95 429 ms) is accuracy, not performance: the 2026-07-24 voice-failure audit showed small.en producing systematically wrong transcripts for command words on real household turns despite identical `initial_prompt` vocabulary that medium.en handles correctly (e.g. "Jarvis, resume" → "my job is resume.", "Jarvis, increase volume" → "great jarvis, increased volume."). small.en also timed out on 3/30 real household clips at the 1500 ms ceiling on the same corpus (including the clip behind one of the misroutes); medium.en produced 0/30 timeouts on the identical corpus, so the swap is a latency-tail improvement despite raising the warm median. Full measurement detail in `openspec/changes/bump-asr-to-medium-en/proposal.md`.

#### Scenario: Warm p50 stays within budget

- **WHEN** the server has handled at least 5 prior `Transcribe` calls (model + Metal kernels warm)
- **AND** a subsequent call carries 2-3 seconds of voice-command audio
- **THEN** the server-measured `dur_ms` is below 1100 ms on the typical path, with a p95 below 1400 ms

#### Scenario: Cold start tolerates Metal kernel compilation

- **WHEN** the server starts for the first time on a fresh deployment (no Metal kernel cache)
- **THEN** the bound port may take up to 240 seconds to come up while whisper.cpp compiles its Metal kernels for the medium.en weights (worst-case upper bound; the actual cold-compile happens lazily on the first `Transcribe` RPC rather than at launchd bind, so the port is typically responsive within ~5 seconds of bind even on a fresh deploy and the kernel-compile time is paid by the first call instead)
- **AND** subsequent restarts (after launchd bootout/bootstrap with the same binary and model) reach the listening state within 5 seconds, using the cached kernels
- **AND** the deploy playbook's port wait_for is configured with a timeout generous enough to absorb the worst-case cold-compile case (300 s, set in `deploy/ansible/roles/macstudio_asr_server/tasks/health_check.yml`)
- **AND** it is recorded that the 240 s cold-compile bound was measured for small.en and is carried forward unverified for medium.en's ~3.3× larger weights — the first production deploy of medium.en is the first real exercise of this path; if `wait_for` times out, the recovery is the one-commit group_vars revert to small.en (whose weights remain on disk) followed by `make deploy-macstudio`

### Requirement: Server runs as a LaunchDaemon on Mac Studio, deployed via Ansible

The ASR server SHALL be deployed as a long-running LaunchDaemon on Mac Studio (`MazdasMacStudio`). The plist SHALL be installed at `/Library/LaunchDaemons/co.radiobox.asr-server.plist` (LaunchDaemon, NOT LaunchAgent — the Mac Studio is headless infrastructure and ASR availability MUST NOT depend on a user being logged in). The plist SHALL set `RunAtLoad=true` and `KeepAlive=true` so the service starts at boot and is restarted on crash. The plist SHALL log stdout and stderr to `/usr/local/var/log/radiobox-asr-server.{out,err}.log`. The bind address SHALL be configurable via `RADIOBOX_ASR_BIND_ADDR` (default `0.0.0.0:8645`).

Deployment SHALL be Ansible-driven via a `mac_studios` inventory group and a `macstudio_asr_server` role, invoked through `make deploy-macstudio`. The role SHALL be idempotent: re-running it with no source changes SHALL be a no-op (no service restart, no rsync). The role SHALL: (1) install the cross-built `aarch64-apple-darwin` binary at `/usr/local/bin/radiobox-asr-server`, (2) ensure the GGML model file exists at `/usr/local/var/radiobox/models/ggml-medium.en.bin` (download once, checksum-verify on every run; prior model files MAY remain on disk untouched to support a one-step rollback), (3) template the LaunchDaemon plist with `RADIOBOX_ASR_MODEL_ID=whisper.cpp/ggml-medium.en`, (4) on any change, run `launchctl bootout system/co.radiobox.asr-server` then `launchctl bootstrap system /Library/LaunchDaemons/co.radiobox.asr-server.plist`, (5) wait for the bound port to accept TCP and fail the play if it doesn't come up.

The model URL and sha256 SHALL be pinned in `deploy/ansible/inventory/group_vars/mac_studios.yml`; specifically `radiobox_asr_model_url` SHALL be `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.en.bin` and `radiobox_asr_model_sha256` SHALL be the verified sha256 of the fetched file. Switching to a different GGML model SHALL be a single commit that updates `radiobox_asr_model_id`, `radiobox_asr_model_filename`, `radiobox_asr_model_url`, and `radiobox_asr_model_sha256` together. Prior model files (small.en, base.en) SHALL remain on disk, unreferenced, so a rollback is a one-commit revert of the four group_vars.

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

- **WHEN** an operator runs `make deploy-macstudio` after the model URL and sha256 have changed (e.g. small.en → medium.en)
- **THEN** the role downloads the new `.bin` file to `/usr/local/var/radiobox/models/`, checksum-verifies it, and fails fast if the sha256 does not match
- **AND** updates the LaunchDaemon's `RADIOBOX_ASR_MODEL_PATH` and `RADIOBOX_ASR_MODEL_ID` to reflect the new model
- **AND** restarts the daemon so the new model is loaded
- **AND** leaves prior model files in place (no garbage collection) so a rollback is a one-commit revert of the group_vars

### Requirement: Server stays operational independent of orchestrator

The ASR server SHALL not depend on the orchestrator, the resolver, or any other Radiobox service for its own startup or runtime. It SHALL load its model from a local path on Mac Studio and serve transcription requests indefinitely without external state. Restarting the orchestrator, resolver, satellite, or Ollama SHALL have no effect on the ASR server's availability.

This independence keeps the failure modes simple: ASR up/down is one boolean from the orchestrator's perspective, with no entanglement with other services' health.

#### Scenario: Orchestrator restart does not affect ASR server

- **WHEN** the orchestrator container is stopped and restarted
- **THEN** the ASR server's PID does not change
- **AND** the next `Transcribe` RPC from the restarted orchestrator succeeds without server-side initialization delay

