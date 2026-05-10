## 1. Set up the spike environment on the laptop

- [x] 1.1 Create an isolated venv for the spike alongside the repo (not inside it, to avoid polluting `git status`): `mkdir -p ~/radiobox-asr-spike && cd ~/radiobox-asr-spike && python3 -m venv .venv && source .venv/bin/activate`.
- [x] 1.2 Install dependencies: `pip install useful-moonshine-onnx librosa jiwer tomli`. Save versions to `requirements.txt`.
- [x] 1.3 Confirm ONNX Runtime detects the CoreML execution provider: `python3 -c "import onnxruntime as ort; print(ort.get_available_providers())"` should list `CoreMLExecutionProvider`. If only `CPUExecutionProvider` appears, install/upgrade `onnxruntime` (CoreML support is in the macOS wheel).

## 2. Point the spike at the corpus in-tree

- [x] 2.1 No copy needed — the spike script reads `sounds/manifest.toml` and `sounds/*.wav` directly from the repo path on the laptop.
- [x] 2.2 Verify the manifest parses: `python3 -c "import tomli; m=tomli.load(open('/Users/mazdahewitt/projects/Radiobox/sounds/manifest.toml','rb')); print(len(m['entry']))"` should print 54. (Actual: 61 — corpus grew since the spike was drafted; using 61 entries.)

## 3. Write the spike script

- [x] 3.1 Create `~/radiobox-asr-spike/run-spike.py` that:
  - Loads `sounds/manifest.toml` (tomli)
  - For each entry: decodes the WAV via `librosa.load(file, sr=16000, mono=True)`, runs Moonshine inference (`useful_moonshine_onnx.transcribe`), captures the resulting transcript and elapsed wall-clock
  - Per file: 1 cold run (separate process or first-call timer) + 5 warm runs (median of 5 timings)
  - Computes per-file WER vs the `transcript` field via `jiwer.wer` (lowercase + strip punctuation before comparison; `jiwer` has built-in transforms)
  - Aggregates: total WER (`jiwer.wer(refs, hyps)`), latency p50/p95 (warm), latency cold
  - Records the regex-misroute check: hand each Moonshine transcript through a small lookup table (`stop`, `pause`, `resume`, `play radio (one|two|...|six|asian network)`, `set a timer for ...`) and compare the routed tool against the expected `tool` from the manifest
  - Writes the markdown report to `/tmp/radiobox-baseline/moonshine-spike.md` (create the dir if missing) per the structure in `specs/asr-validation/spec.md`
- [x] 3.2 Test the script on 2-3 files first to validate the pipeline before running the full 54. (Smoke-tested on 3 then 5 files; revealed two issues fixed before the full run: ORT was defaulting to CPU only, and WER was inflated by digit/word formatting differences — both addressed in the final script.)

## 4. Run the spike and capture the report

- [x] 4.1 Run the full spike: `python3 run-spike.py 2>&1 | tee spike.log`. Expect ~1-2 minutes total wall-clock (54 files × ~6 runs each). (58 files run; 3 files referenced in manifest were missing from `sounds/`: `play-the-food-chain.wav`, `play-the-kitchen-cabinet.wav`, `play-the-food-program.wav`.)
- [x] 4.2 The report writes directly to `/tmp/radiobox-baseline/moonshine-spike.md` on the laptop — no SCP needed.
- [x] 4.3 Sanity-check the report:
  - Per-file table has 58 rows (corpus has 61 entries; 3 WAVs missing on disk).
  - Hardware fingerprint section names the laptop (M4 Pro / Mac16,8), ONNX Runtime 1.26.0, moonshine/tiny variant + encoder sha256, and the active providers `[CoreMLExecutionProvider, CPUExecutionProvider]`.
  - Laptop p50 (47.6 ms) and Studio extrapolation (59.5 ms) both shown.
  - Recommendation `**Pivot to whisper-MLX small.en**` applies the 100 ms threshold to the Studio extrapolation; here latency passes but WER (22.05%) and regex (20 misroutes) fail.

## 5. Repeat with `moonshine/base` if `tiny` partially passed

- [x] 5.1 If the recommendation from step 4 is "Pivot to moonshine/base", re-run the spike script with `model="moonshine/base"`. No script changes needed beyond the model parameter. Append the second run's report to `/tmp/radiobox-baseline/moonshine-spike.md` so both runs are visible side-by-side. **Skipped — recommendation is "Pivot to whisper-MLX small.en", not moonshine/base. Per design D6: "If WER fails: don't pivot to a different Moonshine size."**

## 6. Decide and write up

- [x] 6.1 Read the recommendation. If "Build Story A", proceed to 6.2. Otherwise (any pivot), proceed to 6.3. (Recommendation is pivot to whisper-MLX small.en — proceeding to 6.3.)
- [x] 6.2 Open the follow-up `moonshine-asr-server` OpenSpec proposal — full implementation: `crates/radiobox-asr-server/` (tonic gRPC), `crates/radiobox-asr-client/` (orchestrator client), launchd plist on Mac Studio, orchestrator wiring (regex pre-parser + ASR client + text-to-gemma fallback), three-step delivery shape (server → client → wire-in) like concurrent-canned-confirm. **Skipped — Story A is not green-lit.**
- [x] 6.3 Write the pivot decision to a short follow-up memory at `project_followup_asr_pivot.md` naming the specific alternative model and what the spike numbers were so a future revisit knows the data point. Don't open a Story A proposal.

## 7. Wrap-up

- [x] 7.1 Update the `project_latency_observability` memory with the spike result and the chosen path forward (Story A or pivot).
- [x] 7.2 If the spike script is worth keeping (likely yes — useful as a regression detector when Story A lands), move it from `~/radiobox-asr-spike/` into the repo at `scripts/spikes/run-moonshine-spike.py` with a brief `scripts/spikes/README.md` noting "ad-hoc spike, not part of CI". Otherwise leave it in the venv directory and let it bit-rot.
- [x] 7.3 (Optional, only if laptop result lands within 10% of the threshold) re-run on Mac Studio for confirmation. Same script, ssh + venv setup. Append the Mac Studio numbers to the report alongside the laptop numbers. **Skipped — the laptop p50 of 47.6 ms (Studio extrapolation 59.5 ms) is well outside the 10% confirmation margin around the 100 ms threshold; latency is unambiguously a PASS and the recommendation pivots on WER, which is hardware-independent.**
- [x] 7.4 Archive this `moonshine-asr-spike` change once the recommendation is captured (whether Story A or pivot). The change has done its job. (Recommendation: build Story A on whisper-MLX base.en, captured in `project_followup_asr_pivot.md`.)
