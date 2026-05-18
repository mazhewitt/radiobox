# Remove the audio-in path from the voice intent LLM call

Status: resolved
Resolved: 2026-05-18 — landed via `openspec/changes/remove-voice-intent-audio-path/`
Reported: 2026-05-17
Reporter: mazda

## Description

`crates/radiobox-voice/src/ollama.rs::chat` sends `input_audio` WAV bytes
directly to Ollama's `/v1/chat/completions` (mapped into the Images slice
by Ollama's OpenAI-compat shim). This forces the voice intent model to be
audio-multimodal, which blocks moving to faster quants:

- `gemma4:e4b-nvfp4` is text-only — same WAV produces
  `"I can't see any specific request in the image..."` and zero tool_calls.
  Pi verify ZW6 fails as a result (2026-05-17).
- `gemma4:e4b` (Q4_K_M) handles audio and is the only quant we can ship.

ASR was already chosen for Story A
(see [project_followup_asr_pivot](.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_asr_pivot.md)
— whisper-MLX `base.en`, 38 ms warm on Studio, 8.63% WER) but the wakeword
fast path still bypasses it and goes straight to LLM with WAV.

## Goal

Drop the audio leg from `ollama.rs::chat`. The intent path becomes:

```
wakeword → /listen (audio) → orchestrator → ASR → text → LLM (tool_calls)
```

This unlocks:
- Any text-only quant (NVFP4, OptiQ-once-mlx-supports-it, etc.)
- Cleaner ranker / picker / chat surfaces since they all share one shape
- Removing `chat_with_text_fallback` (the audio-failure retry path)

## Affected surfaces

- `crates/radiobox-voice/src/ollama.rs` — `chat`, `chat_with_text_fallback`
- `crates/radiobox-voice/src/types.rs::Input` — drop `audio` field or keep
  as transitional
- ASR plumbing: needs to be on by default on Pi (currently
  `RADIOBOX_ASR_ENABLED=false` per `radiobox-pi.yml`)
- Memory `project_voice_audio_refusal` becomes obsolete

## Open questions

- ASR server reliability bar: today's Mac Studio whisper-MLX doesn't have
  a LaunchDaemon (memory `project_followup_ollama_macstudio_autostart`).
  Pi orchestrator would gain a hard dep on the ASR server being warm.
- Fallback when ASR returns empty/garbage: today the LLM audio path can
  sometimes salvage a tool call from a noisy transcript. Removing audio
  means a bad ASR turn = no recourse.
- `.scratch/asr-fast-path-missing-on-utm-makes-zw6-time-out` and
  `.scratch/listen-text-input-and-asr-placement` look related — fold
  in before promoting.
