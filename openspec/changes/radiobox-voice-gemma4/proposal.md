## Why

Phase 3 requires turning transcribed speech into the structured commands the orchestrator already consumes. DESIGN.md originally split this into Whisper (STT) plus a separate intent-parsing LLM (Qwen ~30B). Today's exploration established that **Gemma 4 E4B-it does both jobs in one forward pass**: a single ~4.5B multimodal model takes audio in and emits a function tool call out. This collapses two stages into one, shrinks the memory footprint from ~20GB to ~4GB, and removes an integration (whisper-rs). Text-mode smoke tests passed cleanly at 700–1200ms warm latency; audio-mode works on clean TTS input via Ollama's OpenAI-compat endpoint. The remaining risk — encoder accuracy on real-world recordings — is what this change exists to confront.

## What Changes

- New crate `crates/radiobox-voice/` with a single public entry point: `audio_or_text → Command`.
- Ollama client module targeting `POST /v1/chat/completions` with OpenAI-style `input_audio` content parts (Ollama's native `/api/chat` Message struct has no audio field).
- Tool schema definitions for six BBC audio commands, shared as the single source of truth: `play_live_radio`, `play_podcast`, `play_programme`, `search`, `playback_control`, `now_playing`. Every tool carries a `heard_text` string argument the model fills with its transcript for debuggability.
- Entity resolution in Rust: model emits human-readable names (`"Radio 4"`, `"Desert Island Discs"`); a fuzzy matcher over existing `radiobox-common` mappings resolves them to canonical IDs before the command reaches the orchestrator.
- Thinking/reasoning mode disabled — identifying the correct toggle on the OpenAI-compat endpoint is part of this change (on `/api/chat` it's `"think": false`; equivalent on `/v1/...` is currently unknown and adds ~150 tokens of latency tax if left on).
- Two new `radiobox` CLI subcommands:
  - `radiobox say "<text>"` — text-mode intent, validates the prompt and tool schema without audio.
  - `radiobox listen <path-to-wav>` — audio-mode intent, reads a WAV file and runs it end-to-end.
- Gate: `radiobox listen sounds/play-radio-4.wav` → audio plays in VM. Same as the Phase 2 gate but driven by speech instead of typed arguments.
- **Test audio corpus**: a diverse set of real recordings under `sounds/` covering each tool, a range of BBC proper nouns (stations, podcasts, programmes), conversational phrasings, noisy environments, accents, and push-to-talk artefacts. The user supplies the recordings; this change defines the corpus layout, a manifest mapping each file to its expected tool call, and an eval harness that runs the full corpus against Gemma and reports pass rate + mismatches. This is the primary feedback loop for the de-risking question ("can a 4B model handle our domain on real audio?").

**Out of scope** (future phases or separate changes):
- MCP server wrapping the orchestrator — orthogonal, separate change.
- Wake word detection — Phase 5.
- Live microphone capture — Phase 5 (WAV-file input is enough to validate the pipeline).
- TTS response via Piper — commands execute silently for now.
- Whisper-rs fallback — only if the encoder proves inadequate on real recordings.

## Capabilities

### New Capabilities

- `speech-understanding`: Converts user utterances (audio or text) into structured BBC audio commands via a local multimodal LLM with function calling. Covers tool-schema contract, entity-to-ID fuzzy resolution, transcription trace capture, and the `say` / `listen` CLI surface.

### Modified Capabilities

None. `live-radio`, `podcasts`, `content-resolution`, and `browser-control` remain unchanged — this change adds a new entry point upstream of the orchestrator.

## Impact

- **New crate**: `crates/radiobox-voice/`, added to the workspace `Cargo.toml`.
- **New dependencies** (on `radiobox-voice`): `reqwest` with JSON (already in workspace), `serde`/`serde_json`, `base64`, `tokio`. No native FFI additions — Ollama is reached over HTTP.
- **New runtime dependency**: Ollama daemon on the Mac Studio with `gemma4:e4b` pulled. Development currently happens on macOS laptop, which also needs Ollama for `radiobox say` / `radiobox listen` to work locally.
- **Orchestrator CLI** (`crates/radiobox-orchestrator/src/main.rs`): new `say` and `listen` subcommands delegating to `radiobox-voice`, then reusing the existing `resolve::resolve` + `playback::play` path.
- **radiobox-common**: no schema change; existing fuzzy-resolution helpers for stations and podcasts get called from a new site. May extract a shared `resolve_entity` helper if current APIs don't cover programme-name matching.
- **DESIGN.md**: already updated (commit preceding this change) to reflect the collapsed speech-understanding pipeline and the Ollama OpenAI-compat endpoint caveat.
- **Deployment target**: Mac Studio (brain). No VM or Pi changes.
- **Phases**: Phase 3 per DESIGN.md. Completes the speech side; MCP server and wake word are separate, later changes.
