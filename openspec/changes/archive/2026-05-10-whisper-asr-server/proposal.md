## Why

The `moonshine-asr-spike` (2026-05-10) measured four candidate ASR models against the 58-WAV UK English voice corpus on the laptop. **whisper-MLX base.en** was the only model to clear both hard thresholds: 30.5 ms warm p50 (38.1 ms Mac Studio extrapolation, 2.6× under the 100 ms budget) and 8.63% aggregate WER (under the 10% target). The two losing axes — Moonshine's WER (22%), small.en's latency (90 ms / 113 ms Studio) — both kill the candidate.

This proposal cashes in the spike: stand up a Rust gRPC ASR server on Mac Studio running whisper-MLX base.en, add a regex pre-parser in the orchestrator that dispatches closed-set commands (stop / pause / resume / "play radio N" / "play 6 music" / "set a timer for X") directly to the existing tool dispatchers without ever calling gemma, and fall back to gemma-on-text for anything the regex doesn't match. Expected wall-clock saving on the most common turns: **~1.5 s** (skips the ~1.8 s warm `voice.intent` Ollama call; ASR adds ~40 ms; regex matching is ~µs; net win ≈ gemma cost minus ASR cost ≈ 1.5 s).

This is Phase 3 latency tuning. The gain matters because every `play radio 4`, `stop`, `pause`, and `set a 10 minute timer` turn — the bulk of real usage — currently pays the full gemma round-trip.

## What Changes

- **NEW**: `crates/radiobox-asr-server` — Rust binary on Mac Studio using `tonic` + `prost` for gRPC, FFI to whisper-MLX (via the `mlx-rs` crate or a thin Swift bridge if `mlx-rs` doesn't yet expose whisper). Exposes one RPC: `Transcribe(audio_bytes) → { transcript, dur_ms, model_id }`.
- **NEW**: `crates/radiobox-asr-client` — Rust client crate consumed by the orchestrator. Wraps the gRPC call with a timeout (default 500 ms) and exposes a `transcribe(wav: &[u8]) -> Result<String>` async function.
- **NEW**: `crates/radiobox-orchestrator/src/intent_regex.rs` — closed-set regex pre-parser. Takes ASR transcript text, returns `Option<Command>` for the canonical patterns. Defaults to `None` (fall through to gemma) on any miss.
- **MODIFIED**: `crates/radiobox-orchestrator/src/http.rs` `/listen` handler — new path order: (1) call ASR → transcript text, (2) try regex pre-parser → if `Some(Command)`, dispatch directly, (3) otherwise fall back to gemma-on-text via the existing `/say`-style path. Audio-input-to-gemma (the current `/v1/chat/completions` audio path) becomes a fallback for cases where ASR fails entirely (gRPC unreachable, timeout).
- **NEW**: `deploy/macstudio/launchd/co.radiobox.asr-server.plist` — launchd unit to run the ASR server at boot. Mac Studio is not Quadlet/Podman (per `reference_mac_studio.md` it hosts only Ollama plus whatever services we add as launchd units); this stays consistent.
- **NEW**: Deploy script `deploy/macstudio/install-asr-server.sh` — rsync the binary + plist to `MazdasMacStudio`, register the launchd unit, restart it.
- **NEW**: Telemetry — add `voice.asr` and `voice.regex_match` spans alongside the existing `voice.intent` span. The pre-parser path emits `voice.regex_match{ matched: true }` and skips `voice.intent`; the fallback path emits `voice.regex_match{ matched: false }` followed by `voice.intent` as today.
- **NEW**: 6 closed-set regex pattern hardenings the spike identified as gaps: `i want to listen to 6 music`, `put the world service on`, `radio four` (word form), `bbc radio 4`, `radio one`, `six music`. These are already-correct ASR transcripts that the current closed-set patterns don't match.
- **MODIFIED**: `speech-understanding` capability — the existing "no Rust pre-parser as a fallback for gemma refusal" requirement is preserved in spirit but a sibling requirement is added covering the **new** pre-parser-first / gemma-fallback shape. The two are not in conflict: the rejected design was "gemma → if refused, regex"; the accepted design is "regex on ASR transcript → if no match, gemma".
- **MODIFIED**: `latency-observability` capability — adds `voice.asr` and `voice.regex_match` to the orchestrator stages list.

## Capabilities

### New Capabilities

- `asr-server`: defines the gRPC contract, deployment shape, latency budget, and health-check semantics for the Mac Studio ASR server. This is a runtime capability with a real wire contract that the orchestrator depends on.

### Modified Capabilities

- `speech-understanding`: adds the regex-first / gemma-fallback dispatch order for `/listen`, scoped strictly to ASR transcript text (not as a fallback for gemma refusal — that prior decision stands).
- `latency-observability`: adds `voice.asr` and `voice.regex_match` to the orchestrator-stage list so the new path is observable in the existing waterfall report.

## Impact

- **Code**: New `radiobox-asr-server` crate (~500 LOC: tonic boilerplate, MLX FFI, model load, /transcribe RPC). New `radiobox-asr-client` crate (~150 LOC: gRPC stub + timeout wrapper). New `intent_regex.rs` module (~200 LOC including 30+ patterns and unit tests). Modified `/listen` handler (~50 LOC change to thread the new path). Total: roughly one Tuesday's work per crate, three crates.
- **APIs / wire format**: New gRPC service `radiobox.asr.v1.Asr/Transcribe` between orchestrator and Mac Studio. No change to the satellite ↔ orchestrator HTTP surface. No change to the orchestrator ↔ resolver surface.
- **Configuration**: New env vars: `RADIOBOX_ASR_URL` (default `http://192.168.1.117:8645`), `RADIOBOX_ASR_TIMEOUT_MS` (default 500), `RADIOBOX_ASR_FALLBACK` (default `gemma_audio` — enum: `gemma_audio` | `gemma_text` | `error`). Mac Studio: `RADIOBOX_ASR_MODEL_PATH`, `RADIOBOX_ASR_BIND_ADDR`.
- **Dependencies**: New Rust deps: `tonic`, `prost`, `mlx-rs` (or shell out to whisper.cpp via subprocess if the MLX FFI doesn't pan out — design.md covers the fallback). New deploy artifact: a launchd plist on Mac Studio.
- **Deployment**: Mac Studio gains a second launchd-managed service (Ollama is the first). No change to Pi or VM deployment. The orchestrator container needs the new env vars wired through Quadlet `Environment=` lines.
- **Risk**: Medium. The `mlx-rs` Rust binding may not expose whisper directly — the spike used Python/Swift, and `mlx-rs` coverage of whisper is unverified. The design covers a fallback (subprocess-call a thin Swift wrapper or whisper.cpp Metal binary) that loses ~5 ms but stays within budget. The bigger risk is that the orchestrator's new dispatch order regresses some currently-working voice flow — the speech-understanding delta requires that the existing eval corpus continue to pass end-to-end.
- **Out of scope**: Replacing gemma entirely (only closed-set commands skip gemma — open-ended asks still go to gemma). Real-time / streaming ASR (one-shot per voice turn is fine; the satellite already buffers the post-wake utterance to a complete WAV before posting). Training or fine-tuning (off-the-shelf base.en works). Adding an ASR layer to the Pi (the satellite stays just-a-microphone). Replacing the existing audio-to-gemma path entirely — it remains as the fallback when ASR is unreachable.
