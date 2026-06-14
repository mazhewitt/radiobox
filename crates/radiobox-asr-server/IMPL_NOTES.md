# radiobox-asr-server — implementation notes

## Path decision (task 1.3, 2026-05-10)

**Chosen: Path C — `whisper-rs` (whisper.cpp FFI) with Metal + CoreML features.**

Path A (mlx-rs direct) is rejected. The probe at `/tmp/mlx-whisper-probe` confirmed `mlx-rs` v0.25.3 is a numerical / NN-primitive framework (transformer layers, attention, FFT, conv2d, safetensors loader) but ships **no whisper API and no public Rust port**. Building Path A would mean porting Whisper's encoder/decoder + mel-spec frontend from PyTorch to mlx-rs ourselves — multi-day work, not the 1-hour gate the design budgeted. The closest precedent (`qwen3-asr-rs`) shows it's possible but is bespoke per-model and far from drop-in.

Path B (Swift sidecar via WhisperKit) and original Path C (whisper.cpp Metal subprocess) both involve subprocess IPC. We can do better:

`whisper-rs` v0.16.0 (Codeberg / crates.io, MIT-equivalent licence) wraps `whisper.cpp` directly via FFI in-process. Crate-level feature flags include `metal`, `coreml`, and `openmp`. No Python, no Swift toolchain, no subprocess — single Rust binary, Metal-accelerated, CoreML-acceleratable. Production-grade ergonomics for an ASR server.

The cost vs. mlx-whisper (the model the spike validated):
- **Latency**: design D3 estimated whisper.cpp Metal at ~50 ms; the spike's mlx-whisper was 30 ms. Both well under the 100 ms Studio budget. A confirmation measurement on the laptop is task 3.1.
- **Model file**: GGML format (`ggml-base.en.bin` from the whisper.cpp model zoo) instead of MLX's safetensors. Same underlying OpenAI base.en weights, different serialisation. WER is expected to match the spike's 8.63% — task 8.3 (eval-corpus pass-rate) will catch any regression.

**Implication for design D3**: rename the chosen path to "Path C — `whisper-rs` FFI" to make it explicit we're using the Rust binding, not a subprocess. The original "Path C subprocess" framing was conservative; `whisper-rs` is the better artifact.

## Probe artifact

`/tmp/mlx-whisper-probe` exists as a stub `cargo new` project. It can be deleted once this note is committed; nothing in it is load-bearing beyond the `cargo info mlx-rs` and `cargo info whisper-rs` runs that informed the decision.

## Measured latency (laptop, M4 Pro, 2026-05-10)

End-to-end `grpcurl → tonic → whisper-rs (Metal) → tonic → grpcurl`, `play-radio-4.wav` (16 kHz mono 16-bit PCM, ~1.3 s):

- Cold (first call after server start, includes Metal kernel compile): **235 ms** in-process unit test (`AsrService::transcribe_wav`).
- Warm via gRPC, 10 sequential calls: 55, 44, 44, 44, 43, 43, 43, 43, 43, 43 → **p50 ≈ 43 ms**.

Studio extrapolation (×1.25 from `project_latency_observability` 2026-05-08): ~54 ms warm p50. The 100 ms Studio budget has comfortable margin (~2× headroom).

Comparison: the spike measured mlx-whisper at 30.5 ms warm p50 in-process Python. whisper.cpp Metal via `whisper-rs` adds ~13 ms per call (probably Metal kernel batching differences) but stays within the same ballpark and is implemented in pure Rust — the deployment win outweighs the small latency delta.

Transcript correctness check across 7 sounds/ WAVs (server warm):

| WAV | transcript | dur_ms |
|---|---|---|
| `play-radio-1.wav` | `play radio 1` | 62 |
| `play-radio-2.wav` | `play radio 2` | 43 |
| `play-radio-3.wav` | `play radio 3` | 42 |
| `play-radio-4.wav` | `a radio 4.` ⚠ | 65 |
| `play-radio-4-extra.wav` | `play radio 4 extra.` | 45 |
| `play-radio-1xtra.wav` | `play radio 1 extra.` | 45 |
| `play-6-music.wav` | `play 6 music.` | 43 |
| `can-you-put-on-radio-4.wav` | `can you put on radio 4, please?` | 52 |

⚠ The `play-radio-4.wav` outlier is a **WAV defect, not a model error** — the recording is clipped at the start, half the leading "p" is missing. base.en is faithful to the audio. Re-record or trim a different reference if we want a clean baseline reference.

The `1xtra → "1 extra"` ITN normalisation is the same behaviour the spike observed with MLX. The closed-set regex pre-parser must accept "radio 1 extra" (and synonyms) as the canonical form for `1xtra`.

## Model file

`ggml-base.en.bin` (147 MB), downloaded from `https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin` to `~/.cache/radiobox/models/ggml-base.en.bin`. Same OpenAI base.en weights as the spike's MLX variant; different serialisation (GGML vs safetensors).

## How to run on the laptop for dev

```bash
make asr-server-dev
```

…which does the equivalent of:

```bash
RADIOBOX_ASR_MODEL_PATH=$HOME/.cache/radiobox/models/ggml-base.en.bin \
RADIOBOX_ASR_BIND_ADDR=0.0.0.0:8645 \
cargo run --release -p radiobox-asr-server
```

For Fusion VM clients: bind to `0.0.0.0:8645` (default), point the orchestrator at `http://<laptop-lan-ip>:8645`.

Laptop LAN IP at the time of writing: **`192.168.1.234`** (`ipconfig getifaddr en0`). Will change with DHCP — re-run `ipconfig getifaddr en0` if the Fusion VM can't reach the server.

## Mac Studio (M1 Max) measurements — 2026-05-10

After deploying via Ansible (`make deploy-macstudio`):

- Cold start (first launchd boot, includes Metal kernel compilation): ~60-120 s before the bound port comes up. Subsequent restarts (after `launchctl bootout` then `bootstrap` with the same binary): ~2 s. Metal kernels are cached after first compile.
- First Transcribe RPC after start: 2209 ms (Metal kernel JIT still settling).
- 5 warm calls on `sounds/play-radio-4.wav` (16 kHz mono int16): 146, 157, 159, 184, 195 ms → **p50 = 159 ms**.

The spike's predicted ×1.25 hardware factor (derived from gemma latencies) does **not** hold for whisper.cpp Metal: M1 Max is ~4× slower than M4 Pro on this workload (159 vs 43 ms). The original spec's `p50 < 100 ms` was relaxed to `p50 < 200 ms` post-measurement. Decisive win remains: 159 ms vs ~1.8 s gemma round-trip = ~1.6 s saved per fast-path turn.
