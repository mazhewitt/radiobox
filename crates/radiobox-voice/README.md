# radiobox-voice

Speech understanding for Radiobox: an utterance (typed text or a WAV recording)
becomes a structured [`ResolvedCommand`] that the orchestrator can execute.

Internally it drives a local multimodal LLM — **Gemma 4 E4B-it via Ollama** —
through the OpenAI-compat endpoint. The model performs STT and intent parsing
in a single forward pass and emits an OpenAI-style function tool call. This
crate parses that call, resolves human-readable entity names to canonical
IDs via `radiobox-common`, and hands the result back to the orchestrator.

## Prerequisites

1. **Ollama running** locally (or reachable via `OLLAMA_BASE_URL`):

   ```sh
   brew install ollama     # macOS; or follow https://ollama.com
   ollama serve            # background process
   ```

2. **Gemma 4 E4B-it pulled:**

   ```sh
   ollama pull gemma4:e4b
   ```

## Config

`VoiceConfig::default()` reads from the environment:

| Variable                | Default                   | Purpose                           |
|-------------------------|---------------------------|-----------------------------------|
| `OLLAMA_BASE_URL`       | `http://localhost:11434`  | Where to reach the Ollama daemon  |
| `RADIOBOX_VOICE_MODEL`  | `gemma4:e4b`              | Ollama model tag                  |

`keep_alive` is hardcoded to `"24h"` — once the model is loaded, Ollama keeps
it resident so subsequent requests stay warm.

## Usage

From the orchestrator:

```sh
radiobox say "play Radio 4"
radiobox listen sounds/live-radio/play-radio-4.wav
radiobox voice-warmup         # prime the model
radiobox voice-eval --manifest sounds/manifest.toml
```

Programmatic:

```rust
use radiobox_voice::{intent, Input, VoiceConfig};

let cfg = VoiceConfig::default();
let cmd = intent(Input::Text("play Radio 4".into()), &cfg).await?;
println!("heard: {:?}, playable: {:?}", cmd.heard_text, cmd.playable);
```

## Performance

Measured on an M1 Max MacBook, 2026-04-18, release build:

- Cold load (first request after the model is unloaded): **~3.7 s**
- Warm text-mode round trip: **~660–700 ms**
- Warm audio-mode round trip (short WAV): **~950 ms**

The spec requires warm text-mode under 1500 ms — comfortably met.

## Why the OpenAI-compat endpoint

Ollama's native `/api/chat` `Message` struct has no audio field (only `Images`).
The OpenAI-compat handler in Ollama accepts
`content: [{ type: "input_audio", input_audio: { data, format } }]` and routes
the decoded bytes into the internal Images slice. Text-mode uses the same
endpoint for uniformity.

## Escape hatch

If the single-model pipeline proves inadequate for real-recording accuracy
on BBC proper nouns, the fallback is whisper-rs + text-only Gemma. The
crate's public API is `audio-or-text → ResolvedCommand`; swapping internals
leaves the boundary stable. See `openspec/changes/radiobox-voice-gemma4/design.md`
for the full reasoning and risk mitigation.
