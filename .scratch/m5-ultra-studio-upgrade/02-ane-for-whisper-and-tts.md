# Neural Engine (ANE) for Whisper and TTS on the M5 Ultra: what it buys, what it doesn't

Status: ready-for-human — planning note (2026-09-27, Maz + Claude); acts on item 1
(Whisper) and item 4 / `timer-improvements/02` (TTS) of `01-what-the-ultra-buys.md`.
Nothing here is blocked on the machine except the measurements.

## Question

Should Whisper and TTS run on the Neural Engine rather than the GPU once the
M5 Ultra Studio (32-core ANE) arrives?

## Short answer

- **Whisper: yes, as a feature flag, and for isolation rather than speed.**
  whisper.cpp's CoreML path puts the *encoder* on the ANE; the decoder stays
  on Metal. The ASR server already links `whisper-rs` with a `coreml`
  feature available. `design/DESIGN.md` and the archived D3 both say the
  server ships "Metal + CoreML", but `crates/radiobox-asr-server/Cargo.toml`
  enables only `metal` — the ANE path was intended and never switched on.
- **TTS: the ANE is incidental.** The reason to move TTS to the Studio
  (already the plan in `timer-improvements/02`) is voice quality / streaming,
  not compute. If the chosen engine has a CoreML build it can sit on the
  second ANE (see "32 cores" below) and stay off the GPU gemma decodes on;
  if it is an MLX model it shares the GPU. Either is fine at TTS sizes.

## Why isolation is the argument for ASR on the ANE

- The ASR retry rule in `speech-understanding` exists because "the shared
  host is loading another model"; the `asr-server` latency margin is
  explicitly for "Ollama co-tenancy"; and
  `.scratch/asr-deadline-miss-during-ollama-rewarm/` is the same failure.
  An ANE encoder takes ASR off the GPU gemma is using, so ASR latency stops
  depending on what the LLM is doing.
- M5's headline AI gain is the GPU neural accelerators (Apple: >4x M4 peak
  GPU AI compute); the Neural Engine stayed at 16 cores per die with an
  unquantified speed-up. So on M5 the **GPU is probably the faster tensor
  unit**, and Metal alone will already cut the current 574 ms warm p50
  (medium.en, M1 Max) substantially. Do not expect the ANE to win on raw
  latency; expect it to win on variance and power.

## Capacity: how big a Whisper the ANE runs

Capacity is not the limit; shape and workflow are.

- Argmax's WhisperKit runs full `large-v3` and `large-v3-turbo` on the ANE.
  Measured large-v3 encoder on an M3 Max ANE: 602 ms for a 30 s window,
  218 ms with their attention-mask trick; real-time streaming at 2.2% WER
  with large-v3-turbo. Unified memory means the 1.5 GB fp16 encoder is a
  non-issue on a Studio.
- The "38 TOPS" per-die figure is an int8 peak; Whisper runs fp16
  activations on the ANE, so budget ~half. Back-of-envelope per 30 s
  encode: ~1.1 TFLOP medium, ~2.3 TFLOP large → roughly 100–200 ms medium,
  250–500 ms large at realistic utilisation on one engine. Consistent with
  the Argmax number above and with whisper.cpp's reported 2–3x encoder
  speed-up for base/small/medium on M1–M4.
- **Model that suits the ANE's shape:** `large-v3-turbo` or
  `distil-large-v3` — a full large encoder (ANE-friendly) with a 4- or
  2-layer decoder (cheap on Metal). This is the same candidate as item 1.
  Turbo has no `.en` variant.

### Constraints that actually bite

1. **Encoder only** in whisper.cpp. Full-model ANE means WhisperKit, the
   Swift sidecar rejected as Path B in the archived `whisper-asr-server`
   design. Only revisit with flag-flip numbers in hand.
2. **Fixed shapes → every call pays for 30 s.** CoreML models compile at a
   fixed input size, so the ANE encoder always chews the full 1500-frame
   window; the Metal path can shorten `audio_ctx` for a 3 s command. Our
   utterances are ≤5 s, so ANE cost per call is flat regardless of clip
   length.
3. **Conversion + first-load time scale with size.** whisper.cpp docs warn
   medium/large take tens of minutes to convert and a lot of RAM; the ANE
   also compiles on first load. Inference-warmth already covers cold
   start, but the 240 s allowance in `asr-server` needs re-measuring.
4. **fp16 everywhere.** Gate with `eval-asr` on the 30-clip household
   corpus (plus a fresh corpus from the audit's asr-divergence rows, per
   item 1), same as the small.en bump did.
5. **Silent fallback.** If the CoreML model fails to load, whisper.cpp
   falls back to Metal without error. Log the active encoder backend at
   startup so a quiet regression is visible in the journal.
6. **New build artifact.** The `mlmodelc` encoder is generated with
   coremltools (Python) and must ship alongside the GGML file via the
   Ansible model-download step, sha256-pinned like the current model.

## "32 ANE cores" is two 16-core engines, not one 32-core engine

The Ultra is two Max dies over UltraFusion; each die has its own Neural
Engine, and Apple's "32-core, 2x the M5 Max" is the sum. Working
assumption (not confirmed from a primary source): **Core ML schedules one
model onto one engine.** A single Whisper encode therefore runs at M5 Max
ANE speed; the second engine buys concurrency (two transcribes at once, or
ASR + a CoreML TTS voice + the wake verifier from item 2) but does not halve
one call's latency. Treat the doubled TOPS as headroom for parallel
workloads off the GPU, not as a faster single ASR turn.

**Check on arrival:** fire two `Transcribe` calls concurrently with the
CoreML encoder enabled. Both at single-call latency = engines used
independently; one waiting on the other = Core ML serialising on one.

## Order of work when the machine lands

1. Deploy the existing binary unchanged; record fresh Metal baselines for
   medium.en (p50/p95 + eval corpus). This is the control.
2. Enable the `coreml` feature + ship the medium.en `mlmodelc`; compare
   p50/p95/variance under Ollama load, cold-start time, and the eval corpus.
   Log the backend at startup.
3. Repeat step 2 with `large-v3-turbo` (item 1) — this is where the ANE
   shape pays off (big encoder, tiny decoder).
4. Run the two-concurrent-transcribes probe above.
5. TTS engine choice (`timer-improvements/02`) is independent of the above;
   note only whether the engine has a CoreML build (second ANE) or is MLX
   (shares GPU with gemma).

Two numbers decide steps 2–3: warm p95 under Ollama co-tenancy, and
household-corpus WER. The change is a feature flag plus one model artifact.

## Sources

- WhisperKit paper (ICML 2025): https://arxiv.org/html/2507.10860v1
- whisper.cpp README (Core ML encoder): https://github.com/ggml-org/whisper.cpp
- whisper.cpp Core ML PR #566: https://github.com/ggml-org/whisper.cpp/pull/566
- whisper.cpp discussion #548 (encoder on ANE): https://github.com/ggml-org/whisper.cpp/discussions/548
- Apple M5 announcement (GPU neural accelerators): https://www.apple.com/newsroom/2025/10/apple-unleashes-m5-the-next-big-leap-in-ai-performance-for-apple-silicon/
- Apple Mac Studio M5 Max / M5 Ultra (32-core ANE): https://www.apple.com/newsroom/2026/08/apple-introduces-new-mac-studio-with-m5-max-and-m5-ultra/
- hollance/neural-engine device notes: https://github.com/hollance/neural-engine/blob/master/docs/supported-devices.md

## Comments

- 2026-09-27 (Maz, via Claude): captured from a design conversation; the
  Cargo.toml-vs-DESIGN.md discrepancy (CoreML documented, never enabled) is
  the concrete finding — fixing the doc or the flag is a one-liner either way.
