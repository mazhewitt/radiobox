# radiobox-voice

Speech understanding for Radiobox: a transcript becomes a structured
[`ResolvedCommand`] that the orchestrator can execute.

The crate drives a local text-only LLM — **Gemma 4 E4B via Ollama** — through
the OpenAI-compat endpoint. ASR happens upstream in the orchestrator; the LLM
receives the transcript as a plain text user message, emits an OpenAI-style
function tool call, and this crate parses that call, resolves human-readable
entity names to canonical IDs via `radiobox-common`, and hands the result back
to the orchestrator.

## Prerequisites

1. **Ollama running** locally (or reachable via `OLLAMA_BASE_URL`):

   ```sh
   brew install ollama     # macOS; or follow https://ollama.com
   ollama serve            # background process
   ```

2. **Gemma 4 E4B NVFP4 pulled** (the text-only quant; matches the default in
   `deploy/ansible/roles/env_rendering/templates/orchestrator.env.j2`):

   ```sh
   ollama pull gemma4:e4b-nvfp4
   ```

## Config

`VoiceConfig::default()` reads from the environment:

| Variable                | Default                   | Purpose                           |
|-------------------------|---------------------------|-----------------------------------|
| `OLLAMA_BASE_URL`       | `http://localhost:11434`  | Where to reach the Ollama daemon  |
| `RADIOBOX_VOICE_MODEL`  | `gemma4:e4b`              | Ollama model tag                  |

`keep_alive` is hardcoded to `"24h"`. Note: the OpenAI-compat endpoint silently
drops `keep_alive` from the request body, so the orchestrator refreshes the
window every 4 minutes via the native `/api/generate` endpoint
(`ollama::refresh_keep_alive`).

## Usage

From the orchestrator:

```sh
radiobox say "play Radio 4"
radiobox listen sounds/live-radio/play-radio-4.wav    # WAV → ASR → text → intent
radiobox voice-warmup                                  # prime the model
radiobox voice-eval --manifest sounds/manifest.toml
```

Programmatic:

```rust
use radiobox_voice::{intent, Input, VoiceConfig};

let cfg = VoiceConfig::default();
let cmd = intent(Input::text("play Radio 4"), &cfg).await?;
println!("heard: {:?}, playable: {:?}", cmd.heard_text, cmd.playable);
```

## Performance

Measured on an M1 Max MacBook, release build:

- Cold load (first request after the model is unloaded): a few seconds
- Warm text-mode round trip: ~660–700 ms

The spec requires warm text-mode under 1500 ms — comfortably met.
