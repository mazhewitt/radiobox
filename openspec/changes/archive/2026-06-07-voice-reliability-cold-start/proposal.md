## Why

The first voice interaction of the morning on 2026-06-07 was a string of cold-start failures: the first ASR call to the Mac Studio whisper server timed out at the 1500 ms client limit (model cold), "play world service" took ~10 s (gemma cold), and two attempts to lower the volume each took ~14 s **and errored** (`outcome:internal`) before an exact `set volume 7` finally worked in 9 ms. Once warm, every call was 334–522 ms. The orchestrator already primes Ollama once at boot, but that warmth does not survive an overnight idle (model eviction) or a Mac Studio Ollama that is started *after* the orchestrator — and the ASR server is never warmed at all. The net effect is that the first command of the day, every day, is unreliable.

## What Changes

- **Warm the ASR (whisper) server proactively.** Add an ASR warmup that the orchestrator fires at boot and re-fires periodically, so the first real transcription of the day pays no Metal-kernel / model-load cost. Mirrors the existing `prime_voice_model` Ollama warmup.
- **Keep gemma warm past boot.** Make the voice-model warmth survive overnight idle and a late Mac Studio start — re-warm on an interval (and/or lazily before the first command after an idle gap) rather than only once in `run_server`. This removes the ~10 s cold-play and the ~14 s cold-aggregator latency.
- **Tolerate near-miss volume phrasings.** "quieter" mis-transcribed as "quanta" (and similar near-misses) currently miss the anchored playback-control volume regex and fall into the slow, frequently-failing aggregator path. Widen the fast-path claim so degraded volume utterances still route to the 9 ms regex handler instead of the LLM. Folds in `.scratch/orchestrator-llm-picks-no-tool` as the failure class this avoids.

## Capabilities

### New Capabilities
- `inference-warmth`: the orchestrator proactively keeps the Mac Studio inference services (whisper ASR + Ollama gemma) warm — at boot and across idle gaps — so the first command after an idle period is not cold.

### Modified Capabilities
- `skill-routing`: PlaybackControlSkill's volume claim tolerates near-miss / mis-transcribed phrasings so degraded ASR output still reaches the fast regex path instead of the aggregator fallthrough.

## Impact

- **Code**: `crates/radiobox-orchestrator/src/server.rs` (`prime_voice_model` → periodic warm loop + ASR warm), a new ASR warmup path against `radiobox-asr-client`, `crates/radiobox-orchestrator/src/skills/playback_control/mod.rs` (volume regex).
- **Services**: adds low-rate background traffic to Mac Studio `:8645` (ASR) and `:11434` (Ollama) over WireGuard. No new deploy units.
- **Scratch issues folded**: `orchestrator-llm-picks-no-tool` (the `outcome:internal` no-tool failure this latency/routing work avoids).
- **Specs touched**: new `inference-warmth`, modified `skill-routing`.
