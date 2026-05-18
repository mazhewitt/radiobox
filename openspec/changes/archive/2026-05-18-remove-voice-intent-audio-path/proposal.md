## Why

The voice intent LLM call currently sends WAV bytes alongside the ASR transcript so Gemma can disambiguate mistranscriptions. This forces the model to be audio-multimodal (`gemma4:e4b` Q4_K_M) and blocks moving to the faster text-only quant (`gemma4:e4b-nvfp4`), which both reduces intent latency and frees the multimodal token budget for richer prompts (longer system messages, few-shot examples, fuller tool descriptions, conversation history). UTM is already pinned to NVFP4 as a forcing function — Pi (prod) is the laggard, and the audio path is the blocker.

## What Changes

- **BREAKING** Voice intent inputs are text-only. `crates/radiobox-voice` no longer accepts or sends WAV bytes to Ollama.
- Remove `input_audio` branches from `radiobox_voice::ollama::chat`; the user message content is always a JSON string.
- Delete `radiobox_voice::ollama::chat_with_text_fallback` (the audio-prose-refusal retry wrapper becomes dead code) and its tests.
- Drop the `audio` field from `radiobox_voice::types::Input`; collapse `Input::text_with_audio`, `Input::audio`, etc. to text-only constructors.
- Orchestrator `/listen` makes ASR mandatory. Delete the `asr_enabled=false` branch, `AsrOutcome::FallThroughAudio`, and the `AsrFallback::GemmaAudio` config variant. Remaining fallback policy: `gemma_text` (placeholder text → router) or `error` (5xx + error TTS).
- ASR-unreachable user experience: error TTS via the existing canned-ack/TTS path ("sorry, I couldn't hear you" — exact wording in design).
- Four scoped skills (timer, weather, bbc, shopping_list) + the aggregator (BBC LLM fallthrough, play_spotify) pass `Input::text(...)` instead of `Input::text_with_audio(...)`.
- Ansible: default `radiobox_voice_model` in `orchestrator.env.j2` switches back to `gemma4:e4b-nvfp4`; `RADIOBOX_ASR_ENABLED` is removed entirely (the variable is gone — ASR is always on), `radiobox_asr_url` set to the Mac Studio whisper server for Pi and the laptop gateway for UTM; UTM's per-host `radiobox_voice_model` override is removed (the default now matches it).
- Update the `speech-understanding` spec to reflect: voice intent is text-only; ASR is mandatory on `/listen`; ASR-unavailable surfaces as error TTS, not as a gemma audio fallback.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speech-understanding`: removes the ASR-fallback-to-gemma-audio requirement and the "WAV uploaded → multimodal LLM" wire shape. Replaces both with a text-only intent contract and an error-TTS-on-ASR-unreachable behaviour.

## Impact

- **Code**: `crates/radiobox-voice/src/{ollama.rs,types.rs}`, `crates/radiobox-orchestrator/src/http.rs` (post_listen, AsrOutcome), `crates/radiobox-orchestrator/src/config.rs` (AsrFallback enum), 4 scoped skills under `crates/radiobox-orchestrator/src/skills/`, the aggregator `llm_fallthrough.rs`, and any tests asserting multimodal payload shape.
- **Deployment**: `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2` default; `deploy/ansible/inventory/host_vars/{radiobox-pi.yml,radiobox-vm.yml}`.
- **Phase**: Phase 3 (on-VM container migration is complete; this is a Phase 3 voice-stack cleanup that paves Phase 4 work on smarter prompts and Phase-5-eligible latency).
- **Tiers / targets**: Tier-agnostic. Affects both deployment targets — Pi (prod, kitchen) and UTM (dev mirror). Mac Studio ASR server is a runtime dependency post-change.
- **Dependencies**: Pi→Mac Studio ASR reachability (port 8645). Already deployed per the `asr-server` spec's LaunchDaemon requirement; the preflight `make verify-pi-asr` is added so the operator MUST verify reachability before `make deploy-pi`.
- **Obsoleted memories** (delete on archive): `project_voice_audio_refusal`, `project_utm_nvfp4_forcing_function`.
- **Out of scope**: ASR model upgrade (parked; revisit from latency stats later), Mac Studio Ollama LaunchDaemon, continued-conversation/no-rewake "please repeat" UX, laptop ASR autostart (dev-only, manual start is fine).
