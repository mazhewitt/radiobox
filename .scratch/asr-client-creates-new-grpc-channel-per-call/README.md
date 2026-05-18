# radiobox-asr-client opens a new gRPC channel on every transcribe call

Status: resolved
Resolved: 2026-05-18 — fixed by `openspec/changes/tighten-voice-turn-latency-budget/` (slice 1). `radiobox_asr_client::AsrClient` holds a persistent `tonic::transport::Channel` (lazy-init via `OnceCell`) and is wired into `ServerState`. Measured impact on Pi: voice.asr.dur_ms p50 565 → 461 ms (−104 ms). Channel-reuse covered by `crates/radiobox-asr-client/tests/channel_reuse.rs` (1 TCP accept across N RPCs).
Reported: 2026-05-18
Reporter: mazda (surfaced by adversarial review of `remove-voice-intent-audio-path` validation; observed live on Pi as 200–350 ms client-side overhead on top of Whisper's 150–270 ms)

## What

[`crates/radiobox-asr-client/src/lib.rs`](../../crates/radiobox-asr-client/src/lib.rs) constructs a fresh `Endpoint` and calls `endpoint.connect()` (with a Tokio timeout wrapper) on every `transcribe()` call, gets a `Channel`, issues one RPC, then drops the channel. So every voice turn pays a full TCP handshake + HTTP/2 SETTINGS exchange to Mac Studio over the LAN.

Live measurement on kitchen Pi (2026-05-18, `make trace-pi`):
- Server-side `dur_ms_server` (Whisper synthesis only): 150–270 ms.
- Client-side `voice.asr.dur_ms` (total): 350–560 ms.
- Delta: 200–350 ms of TCP/HTTP/2 connect-per-call on a warm LAN. Five of the last 20 turns exceeded the 500 ms client timeout and hit the error TTS path.

The immediate fix landed in `remove-voice-intent-audio-path`: bump the Pi `radiobox_asr_timeout_ms` 500 → 1500 ms. That's a workaround. The underlying cost is unnecessary.

## Why it matters now (post-`remove-voice-intent-audio-path`)

ASR is mandatory on `/listen`. The 200–350 ms per-call overhead is now on the critical path of every voice turn. The 1500 ms timeout safely absorbs it but consumes the latency budget the larger goal of this initiative was trying to free up (text-only Gemma was meant to make turns FASTER, not just unblock NVFP4).

## What to do

Switch `radiobox-asr-client` to a lazy-init persistent channel held in `ServerState` (orchestrator side):

- Construct one `tonic::transport::Channel` per `asr_url` at orchestrator boot (or first call, cached).
- The `Channel` is already `Clone` + connection-pool-aware in Tonic; passing a clone into each RPC reuses the underlying connection.
- On transport error (peer reset, mid-connection drop), recreate the channel lazily on the next call. Tonic's default reconnect behaviour might already cover this; verify.
- Expected impact: per-call overhead drops from 200–350 ms → ~5–10 ms (LAN), giving back the budget the timeout bump consumed.

## Worth checking

- Tonic version. Check `Cargo.toml` — recent versions handle reconnect transparently; older versions need explicit reconnect logic.
- The current code-path uses `Endpoint::connect().await.with_timeout(...)` to bound the connect phase. With a persistent channel, the timeout semantics shift: per-call timeout is still needed (server-side Whisper can stall) but the connect time is amortised. Make sure the per-call timeout is still wired through `tonic::Request::set_timeout`.

## Out of scope

- Replacing Tonic / gRPC. The transport choice is fine.
- The `gemma_text` / `error` fallback policy. Already settled.
- The `ollama-keep-alive-ping-loop-is-fragile` scratch (sibling pattern, different client).

## Related

- `openspec/changes/archive/2026-05-18-remove-voice-intent-audio-path/` (when archived) — bumped Pi timeout 500→1500 ms with a comment citing this exact overhead measurement; that comment should reference this scratch issue.
- `.scratch/ollama-keep-alive-ping-loop-is-fragile/` — same shape of workaround on a different client.
