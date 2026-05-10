## Why

We're considering standing up a Rust ASR server on the Mac Studio (Story A from the latency thread on 2026-05-10) using Moonshine + ONNX Runtime via the Rust `ort` crate, to lift the closed-set voice commands ("stop", "play radio four", etc.) out of gemma entirely. The latency win is ~1.5s per turn, which is meaningful — but Moonshine's published WER numbers are on US English benchmarks, and we don't yet know how it performs on UK English with our specific phrasings ("play Radio Four", "stick on Radio 2", "could you put on PM"). Rather than spend weeks writing Rust + gRPC + integration code only to discover the model isn't accurate enough for our corpus, validate the model first.

## What Changes

This is a **measurement-only spike**. No production code changes.

- Run the official `useful-moonshine-onnx` Python package **on the laptop (M4 Pro)** against the existing 54-WAV voice corpus in `sounds/manifest.toml` (Phase 3 latency-tuning work). Extrapolate to Mac Studio (M1 Max) by applying the **+25% slowdown factor** observed empirically with gemma (memory `project_latency_observability`: "M4 Pro laptop 25% faster than M1 Max Studio").
- Measure per-file inference latency (cold load + 5 warm runs each) and compute p50/p95.
- Compute Word Error Rate (WER) by comparing Moonshine's output transcript against the ground-truth `transcript` field already present in the manifest.
- Report results to `/tmp/radiobox-baseline/moonshine-spike.md` with per-file table, summary stats, and a go/no-go recommendation.
- Decision criteria for "Story A is worth building":
  - **p50 latency < 80 ms warm on the laptop** (extrapolates to < 100 ms on Mac Studio at +25% slowdown). Stretch target: ≤ 60 ms laptop (~75 ms Studio).
  - **WER < 10%** averaged across the 54-WAV corpus (target: < 5%). Accuracy doesn't change by hardware.
  - **Zero false-tool risk**: when Moonshine output is fed into the intent regex pre-parser, no canonical command misroutes to the wrong tool.
- If both pass, follow up with the full `moonshine-asr-server` OpenSpec proposal.
- If either fails, document the gap and pivot — first try `moonshine/base` (61M params), then fall back to `whisper-MLX small.en`, finally `candle-metal whisper-small.en`.

Out of scope: writing the Rust `ort` wrapper, the gRPC server, the orchestrator client, any new crates, any Quadlet/launchd config, any production code changes. This spike is Python script + report only.

Phase: Phase 3 latency tuning. The spike runs on the laptop because the dev loop is faster (no SSH dance, immediate iteration), and we already have an empirical hardware factor for translating to the Mac Studio deployment target. If the laptop result lands close to the threshold, we can re-run on Mac Studio to confirm before committing to Story A.

## Capabilities

### New Capabilities

- `asr-validation`: defines what the spike's deliverable must contain (per-file table, summary stats, hardware fingerprint, unambiguous recommendation) so the go/no-go decision is reproducible and not subjective. Not a runtime capability — this is the contract for the spike's output report. Will likely be retired/archived once the spike completes and the follow-up `moonshine-asr-server` proposal lands.

### Modified Capabilities

None. No production spec-level requirements change.

## Impact

- **Code**: None in production. A standalone Python script (run from anywhere with `uv run` or `pip install useful-moonshine-onnx`) that reads `sounds/manifest.toml`, processes each WAV, and emits a markdown report. Lives in `scripts/` or runs ad-hoc — not committed unless the spike succeeds and we want to keep it as a regression-detector.
- **APIs / wire format**: No change.
- **Configuration**: No change.
- **Dependencies**: No new Rust deps. Python `useful-moonshine-onnx` and `librosa` (for WAV decode) installed locally for the spike, not deployed.
- **Deployment**: Spike runs on the laptop in a local venv. No SSH, no Quadlet, no service install. The Mac Studio extrapolation uses the published 25%-slower factor; if laptop numbers land near the threshold, follow-up confirmation on Mac Studio is one SSH away.
- **Risk**: ~zero. The spike doesn't touch any running service. Worst case: we discover Moonshine isn't accurate enough for our accents, and we pivot to a different model — having spent half a day instead of three weeks.
- **Out of scope**: any model retraining or fine-tuning; any comparison against whisper-MLX or candle-metal in this same spike (those are fallback paths if Moonshine fails, not a bake-off).
