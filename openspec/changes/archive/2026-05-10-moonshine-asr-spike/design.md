## Context

The 2026-05-10 latency-tuning thread closed Phase 3's gap (b) (TTS/canned-confirm short-circuit landed in commit `aca2996`) but exposed a new headline cost: `voice.intent` (Ollama gemma) takes ~1.8 s warm and ~12 s cold. The cold-start was fixed by `560a2c9` (Ollama keep_alive ping). The warm cost was traced to prompt growth — 13 tools × ~120 tokens each + a 4900-char system prompt = ~2500 prompt tokens per voice turn.

Story A from the design discussion: stand up an ASR server on Mac Studio, run a regex pre-parser on the transcribed text, and dispatch closed-set commands without ever calling gemma. Expected wall-clock saving ≈ 1.5 s on the most common turns.

Three model paths were compared:
- **Moonshine-tiny via ONNX Runtime** — vendor-published 34 ms latency for 3 s clips on M-series, no 30 s padding overhead, 27 M params. WER 12.00% on the paper's eval set (better than whisper-tiny.en at 12.81%).
- whisper-MLX small.en — ~150-200 ms, 244 MB, well-trodden.
- candle-metal whisper-small.en — ~150 ms, pure Rust today, less novel.

Moonshine looks dramatically better on paper for short-command audio, but **all the published WER numbers are on US English benchmarks** (LibriSpeech, etc.). Our actual inputs are British English ("Could you put on PM", "Stick on Radio 2", "Play Asian Network", "Set a timer for an hour and a half"), recorded in a kitchen via a far-field mic. Before we commit weeks to writing a Rust gRPC server around Moonshine + ONNX, we should validate the model performs on **our** corpus.

The corpus already exists: [sounds/manifest.toml](sounds/manifest.toml) has 54 entries each with a `transcript` field giving the ground-truth utterance. The voice eval harness (`crates/radiobox-voice/src/eval.rs`) already parses this manifest. We can read the same manifest from a Python spike script.

## Goals / Non-Goals

**Goals:**
- Get a defensible answer to "is Moonshine-tiny accurate enough on UK English to be the ASR layer for closed-set voice commands?" in under one day.
- Measure latency on the actual deployment hardware (Mac Studio M1 Max), not a proxy.
- Produce numbers concrete enough to either green-light or kill Story A.
- Identify which specific utterances Moonshine struggles with (so the fallback can be informed).

**Non-Goals:**
- Building any production code. No Rust crate, no gRPC, no orchestrator wiring.
- Comparing all three ASR candidates head-to-head in this spike. We're testing one model; if it fails, the fallback paths get evaluated separately.
- Fine-tuning Moonshine on UK English. If the off-the-shelf model isn't good enough, the answer is "use a different model", not "spend a week fine-tuning".
- Measuring end-to-end latency through the satellite + orchestrator stack. We're measuring just the model-inference portion. End-to-end measurement comes after Story A ships.
- Comparing to gemma-on-audio's existing voice.intent latency. Different question (we already know gemma is ~1.8 s and we know we want to skip it for closed-set).

## Decisions

### D1: Use the official `useful-moonshine-onnx` Python package, not a Rust port

The spike measures the *model*, not the runtime wrapper. ONNX Runtime is the same C++ engine whether driven from Python or Rust (`ort` crate is a thin wrapper). Python gets us to "is this model accurate?" in an hour. Writing the Rust wrapper would take a day and add no signal — if the answer to "should we ship this" is no, the Rust work is wasted.

Latency measured in Python will be within ~5 ms of what Rust would deliver (ONNX Runtime dominates; the Python ⇄ C boundary is one call per inference). We can confidently extrapolate.

**Alternative considered**: write a minimal Rust binary using `ort` directly. Rejected — adds a day of yak-shaving (Rust ONNX setup, model loading) for zero new information.

### D2: Run on the laptop (M4 Pro), extrapolate to Mac Studio with the +25% factor

The laptop is M4 Pro; the deployment target is M1 Max Mac Studio. Memory `project_latency_observability` records the empirically-observed delta from gemma benchmarks: "M4 Pro laptop 25% faster than M1 Max Studio". We treat that as the working factor.

Translating the spike thresholds: Story A requires Mac Studio p50 < 100 ms, so the laptop threshold is **< 80 ms** (`100 / 1.25`). Stretch target Mac Studio < 75 ms → laptop < 60 ms. WER doesn't depend on hardware, so no translation needed.

Why not just run on Mac Studio directly? Iteration speed. The dev loop on the laptop is "edit script, hit enter"; on Mac Studio it's "edit, scp, ssh, run, scp report back". For a one-evening spike, the laptop's dev-loop speed wins. If the result lands within 10% of the threshold (i.e. ambiguous given hardware factor accuracy), re-run on Mac Studio for a confirmatory measurement before committing to Story A.

**Alternative considered**: run on both and present both numbers in the report. Rejected — extra setup overhead for marginal information value. The laptop result + the published factor is good enough to make the go/no-go call with confidence; if it isn't, we re-run on Mac Studio as a follow-up step.

### D3: Use the existing `sounds/manifest.toml` as the corpus

54 WAV files with ground-truth `transcript` fields. Already covers:
- 11 live-radio utterances (canonical "play Radio N" + variants like "stick on Radio 2", "could you put on Radio 4")
- 10 podcast/programme utterances (PM, In Our Time, The Archers, etc.)
- 6 playback control (stop, pause, resume, louder, quieter, next)
- 8 timer commands (start, cancel, pause, resume, extend, query)
- 5 wake-prefixed utterances ("hey jarvis play 6 music", "hey jarvis stop")
- ~14 misc (shopping list, search, panic verbs, "what's playing")

This is a high-quality test set for our actual use case. No need to construct a new one.

### D4: WER computed via the standard formula, not a custom metric

WER = (Substitutions + Deletions + Insertions) / Reference word count. Standard implementation via the `jiwer` Python package (well-maintained, used in HuggingFace eval pipelines). Lowercase + strip punctuation before comparison so we don't penalise "Radio 4." vs "radio 4".

We track WER per-file in addition to the aggregate so we can spot specific utterances Moonshine fails on (e.g. "play Asian Network" — proper noun edge case).

### D5: Latency measurement: cold + 5 warm runs per file

Cold: time-to-first-result after process start (includes ONNX model load).
Warm: 5 sequential runs of the same file, take the median.

ONNX Runtime caches the loaded session, so the cold-start cost is paid once per process, not per file. Per-file warm latency reflects what production would see when the server is hot.

### D6: Decision criteria are absolute, not relative

- p50 warm latency on the laptop < **80 ms** (extrapolates to < 100 ms on Mac Studio at the +25% slowdown factor). Stretch target laptop ≤ 60 ms (~75 ms Studio).
- WER < **10%** on the 54-WAV corpus (target < 5%) — hardware-independent.
- **Zero misroute** when transcript is regex-fed to the closed-set pre-parser ("stop" → playback_control(stop), "play radio 4" → play_live_radio(4), etc.)

If all three pass: write up `moonshine-asr-server` proposal.
If latency fails but WER passes: try `moonshine/base` (61 M params, ~73 ms vendor-published — still under 100 ms).
If WER fails: don't pivot to a different Moonshine size; pivot to whisper-MLX small.en (the fallback path).
If both fail: pivot to candle-metal whisper-small.en (the safe baseline; we know this works).

## Risks / Trade-offs

- **[Risk]** Moonshine's published latency is on a MacBook (likely M1/M2 Pro), not Mac Studio M1 Max. Hardware delta could go either way (Mac Studio has more cores but lower clock). → **Mitigation**: measure on the actual hardware, not assume.
- **[Risk]** WER tested in isolation may pass but the regex pre-parser may struggle with subtle differences ("play Radio four" vs "play Radio 4" — Moonshine likely outputs the spelling). → **Mitigation**: D6 third criterion explicitly checks downstream regex compatibility, not just raw WER.
- **[Risk]** ONNX Runtime on macOS may not auto-pick the CoreML execution provider, defaulting to CPU and inflating latency. → **Mitigation**: explicitly enable `CoreMLExecutionProvider` via `useful-moonshine-onnx` config; verify in spike output that ANE is being used.
- **[Risk]** Far-field kitchen audio with background noise may degrade WER significantly vs studio recordings. → **Mitigation**: the existing corpus is mostly clean recordings, which is the optimistic case. If WER on clean fails, real-world is worse and the answer is "no". If WER on clean passes, follow-up real-world capture is part of Story A's tasks (not this spike's).
- **[Trade-off]** The spike doesn't compare Moonshine head-to-head against whisper-MLX or candle-metal. We test one model deeply, not three shallowly. → **Resolution**: faster decision-making (one day vs one week), and the fallback paths have known characteristics anyway (whisper.cpp / candle-metal benchmarks are public).
- **[Risk]** Spike script gets committed and rots. → **Mitigation**: keep the spike out of `crates/`. Either land it as a one-shot in `scripts/spikes/` (which can carry README "this was run once on date X") or just leave the artifact in `/tmp/radiobox-baseline/` and don't commit the runner. Decision deferred to spike-completion time.
