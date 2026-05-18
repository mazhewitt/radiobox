# Proposal: bump ASR model from base.en to small.en

## Why

Today's 2026-05-18 activations analysis (39 wakeword captures, [.scratch/asr-analysis-2026-05-18/](../../../.scratch/asr-analysis-2026-05-18/compare_base_vs_small.md)) shows the production `whisper.cpp/ggml-base.en` model garbles a large fraction of perfectly clear family utterances — almost every "Hey Jarvis ..." turn comes back as `"play job is ..."`, `"great job ..."`, `"my job is to ..."`, `"play a java's ..."`, or `"playdrive ..."`. With the same `initial_prompt` vocabulary, `ggml-small.en` correctly transcribes "Jarvis", "skip track", "Charli XCX", "PM", "World Service", etc. on the same WAVs, and it produced clean transcripts for all 12 utterances that the production server timed out on. We are paying the latency budget of a state-of-the-art LLM (gemma4:e4b) only to feed it a transcript that's wrong roughly a quarter of the time — fixing ASR is the highest-leverage accuracy improvement available right now.

This is a Phase 3 (on-VM/Pi container migration) regression catch: the choice of `base.en` was made during the Phase 2 ASR-server build for latency reasons, before we had real household audio to measure WER against.

## What Changes

- The Mac Studio ASR server SHALL load `ggml-small.en.bin` (465 MiB f16) instead of `ggml-base.en.bin` (147 MiB f16) as the default model.
- The deployed `RADIOBOX_ASR_MODEL_ID` SHALL become `whisper.cpp/ggml-small.en` so orchestrator span logs and the eval corpus reflect the new model.
- The `asr-server` capability's **Transcription latency budget** requirement SHALL be re-measured against small.en on M1 Max and re-baselined against the deployed `RADIOBOX_ASR_TIMEOUT_MS=1500` ceiling (bumped from 500 ms on 2026-05-15 in commit 90f37c2 to absorb cold-start jitter).
- The deploy playbook SHALL fetch `ggml-small.en.bin` from the whisper.cpp model zoo (`https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin`) with checksum verification, the same shape as the existing base.en download step.
- The orchestrator client `RADIOBOX_ASR_TIMEOUT_MS` SHALL stay at the deployed 1500 ms — it was already tuned for cold-start jitter against base.en and is not touched in this change.
- An ASR-only eval harness SHALL be built (change-scoped Rust binary in `crates/radiobox-asr-server`) since no existing test measures transcript accuracy or per-call decode latency in isolation; the harness's pass-rate and warm p50/p95 numbers gate the rollout.

## Capabilities

### New Capabilities
<!-- none — this is a model swap inside an existing capability -->

### Modified Capabilities
- `asr-server`: change the deployed model from `ggml-base.en` to `ggml-small.en`, update the model-id string in the Transcribe response contract, and re-baseline the warm-latency bound against measurements on M1 Max.

## Impact

- **Code**: `crates/radiobox-asr-server` — the GGML loader takes any model via `RADIOBOX_ASR_MODEL_PATH`, so no production-path Rust changes. One new binary (`src/bin/eval-asr.rs`) added as the change-local measurement tool — see design D4 for why a new harness is needed.
- **Deploy**: `deploy/ansible/inventory/group_vars/mac_studios.yml` — four variables update (`radiobox_asr_model_id`, `radiobox_asr_model_filename`, `radiobox_asr_model_url`, `radiobox_asr_model_sha256`); no role logic changes.
- **Vocabulary**: `deploy/asr-vocabulary.txt` stays unchanged — small.en uses the same `initial_prompt`.
- **Latency**: warm p50 expected to rise from ~159 ms (measured M1 Max base.en) toward ~400–500 ms (extrapolating the spike's small.en M4 Pro 113 ms by the ×4 base.en factor). Well under the deployed `RADIOBOX_ASR_TIMEOUT_MS=1500` ceiling — ~3× headroom for cold-start and contention. Measurement (task 3.3) confirms or aborts.
- **Disk/RAM**: model file goes 147 MiB → 465 MiB; whisper-rs working-set on Metal stays small compared to Ollama gemma4:e4b, no expected co-tenancy issue. To be verified during deploy via `vm_stat` / `top`.
- **Hardware**: Mac Studio M1 Max (`MazdasMacStudio`) only. No Pi or VM impact.
- **Risk**: small.en's *tail* under Ollama co-tenancy may breach 1500 ms more often than base.en's does. base.en's warm p50 is ~159 ms but 12/39 (31%) of yesterday's turns still hit the 1500 ms timeout — that's contention, not decode speed. If small.en compounds that, the accuracy win is canceled by fallback-to-gemma turns. Task 3.3 measures p95 specifically to catch this.
