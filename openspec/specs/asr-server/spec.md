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

The server's `Transcribe` RPC warm-path duration SHALL satisfy `p50 < 200 ms` measured server-side over a rolling window of 100 calls on the deployment hardware (Mac Studio M1 Max), for typical voice-command audio (≤ 5 seconds). Cold-start latency (first RPC after launchd boot, including Metal kernel compilation) MAY take up to 180 seconds; subsequent restarts use the cached kernels and complete within ~2 seconds.

The 200 ms warm bound was set after measurement, not extrapolation. The spike measured the model on an M4 Pro laptop at 30.5 ms (mlx-whisper) / 43 ms (whisper-rs) warm p50; the spike's expected ×1.25 hardware factor (derived from gemma) does NOT hold for whisper.cpp Metal — measured reality on M1 Max is ~159 ms p50, roughly 4× the laptop. Why this is still acceptable: the gemma round-trip the new path replaces is ~1.8 s warm, so even at 159 ms the per-turn saving is ~1.6 s. The bound exists to catch regressions (a future change that drives latency over 200 ms), not to assert a tight performance target.

#### Scenario: Warm latency stays within budget

- **WHEN** the server has handled at least 5 prior `Transcribe` calls (model + Metal kernels warm)
- **AND** a subsequent call carries 2-3 seconds of voice-command audio
- **THEN** the server-measured `dur_ms` is below 200 ms

#### Scenario: Cold start tolerates Metal kernel compilation

- **WHEN** the server starts for the first time on a fresh deployment (no Metal kernel cache)
- **THEN** the bound port may take up to 180 seconds to come up while whisper.cpp compiles its Metal kernels
- **AND** subsequent restarts (after launchd bootout/bootstrap with the same binary and model) reach the listening state within 5 seconds, using the cached kernels
- **AND** the deploy playbook's port wait_for is configured with a timeout generous enough to absorb the cold-compile case

### Requirement: Server runs as a LaunchDaemon on Mac Studio, deployed via Ansible

The ASR server SHALL be deployed as a long-running LaunchDaemon on Mac Studio (`MazdasMacStudio`). The plist SHALL be installed at `/Library/LaunchDaemons/co.radiobox.asr-server.plist` (LaunchDaemon, NOT LaunchAgent — the Mac Studio is headless infrastructure and ASR availability MUST NOT depend on a user being logged in). The plist SHALL set `RunAtLoad=true` and `KeepAlive=true` so the service starts at boot and is restarted on crash. The plist SHALL log stdout and stderr to `/usr/local/var/log/radiobox-asr-server.{out,err}.log`. The bind address SHALL be configurable via `RADIOBOX_ASR_BIND_ADDR` (default `0.0.0.0:8645`).

Deployment SHALL be Ansible-driven via a `mac_studios` inventory group and a `macstudio_asr_server` role, invoked through `make deploy-macstudio`. The role SHALL be idempotent: re-running it with no source changes SHALL be a no-op (no service restart, no rsync). The role SHALL: (1) install the cross-built `aarch64-apple-darwin` binary at `/usr/local/bin/radiobox-asr-server`, (2) ensure the GGML model file exists at `/usr/local/var/radiobox/models/ggml-base.en.bin` (download once, checksum-verify on every run), (3) template the LaunchDaemon plist, (4) on any change, run `launchctl bootout system/co.radiobox.asr-server` then `launchctl bootstrap system /Library/LaunchDaemons/co.radiobox.asr-server.plist`, (5) wait for the bound port to accept TCP and fail the play if it doesn't come up.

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

### Requirement: Server stays operational independent of orchestrator

The ASR server SHALL not depend on the orchestrator, the resolver, or any other Radiobox service for its own startup or runtime. It SHALL load its model from a local path on Mac Studio and serve transcription requests indefinitely without external state. Restarting the orchestrator, resolver, satellite, or Ollama SHALL have no effect on the ASR server's availability.

This independence keeps the failure modes simple: ASR up/down is one boolean from the orchestrator's perspective, with no entanglement with other services' health.

#### Scenario: Orchestrator restart does not affect ASR server

- **WHEN** the orchestrator container is stopped and restarted
- **THEN** the ASR server's PID does not change
- **AND** the next `Transcribe` RPC from the restarted orchestrator succeeds without server-side initialization delay

