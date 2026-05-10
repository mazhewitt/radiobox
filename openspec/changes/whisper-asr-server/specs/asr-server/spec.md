## ADDED Requirements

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

The server's `Transcribe` RPC warm-path duration SHALL satisfy `p50 < 100 ms` measured server-side over a rolling window of 100 calls on the deployment hardware (Mac Studio M1 Max), for typical voice-command audio (≤ 5 seconds). Cold-load latency (first RPC after server start) SHALL satisfy `< 1500 ms`.

These bounds derive from the spike data: whisper-MLX base.en measured 30.5 ms warm p50 on M4 Pro laptop, extrapolating to ~38 ms on M1 Max Studio (×1.25 factor). The 100 ms server-side bound leaves headroom for jitter and kernel scheduling without requiring re-tuning.

#### Scenario: Warm latency stays within budget

- **WHEN** the server has handled at least 5 prior `Transcribe` calls (model warm)
- **AND** a subsequent call carries 2-3 seconds of voice-command audio
- **THEN** the server-measured `dur_ms` is below 100 ms

#### Scenario: Cold latency reported, not silently absorbed

- **WHEN** the server starts and receives its first `Transcribe` call
- **THEN** the call may take longer than the warm bound, but completes within 1500 ms
- **AND** the response's `dur_ms` reflects the true latency including model load
- **AND** subsequent calls within the same process drop to the warm-path range

### Requirement: Server runs as a launchd unit on Mac Studio

The ASR server SHALL be deployed as a long-running launchd-managed service on Mac Studio (`MazdasMacStudio`). The launchd plist SHALL set `RunAtLoad=true` and `KeepAlive=true` so the service starts at boot and is restarted on crash. The plist SHALL log stdout and stderr to `/usr/local/var/log/radiobox-asr-server.{out,err}.log`. The bind address SHALL be configurable via `RADIOBOX_ASR_BIND_ADDR` (default `0.0.0.0:8645`).

The deployment script `deploy/macstudio/install-asr-server.sh` SHALL: rsync the binary to `/usr/local/bin/radiobox-asr-server`, install the plist to `~/Library/LaunchAgents/co.radiobox.asr-server.plist`, unload-then-load the unit, and verify the bound port is listening before exiting.

#### Scenario: Server starts at boot and restarts on crash

- **WHEN** Mac Studio boots
- **THEN** launchd starts the ASR server within 30 seconds
- **AND** if the server process exits non-zero, launchd restarts it within 10 seconds
- **AND** the server is listening on the configured port after restart

#### Scenario: Deploy script verifies the listener

- **WHEN** an operator runs `deploy/macstudio/install-asr-server.sh`
- **THEN** the script rsyncs the binary, installs the plist, and reloads the launchd unit
- **AND** waits up to 10 seconds for the bound port to accept TCP connections
- **AND** exits 0 on success, non-zero with a clear error if the port did not come up

### Requirement: Server stays operational independent of orchestrator

The ASR server SHALL not depend on the orchestrator, the resolver, or any other Radiobox service for its own startup or runtime. It SHALL load its model from a local path on Mac Studio and serve transcription requests indefinitely without external state. Restarting the orchestrator, resolver, satellite, or Ollama SHALL have no effect on the ASR server's availability.

This independence keeps the failure modes simple: ASR up/down is one boolean from the orchestrator's perspective, with no entanglement with other services' health.

#### Scenario: Orchestrator restart does not affect ASR server

- **WHEN** the orchestrator container is stopped and restarted
- **THEN** the ASR server's PID does not change
- **AND** the next `Transcribe` RPC from the restarted orchestrator succeeds without server-side initialization delay
