## 1. Crate scaffolding (mac-studio)

- [ ] 1.1 Add `crates/radiobox-voice` to the workspace `Cargo.toml` members list
- [ ] 1.2 Scaffold the crate with `lib.rs` exposing the public entry point: `pub async fn intent(input: Input, cfg: &VoiceConfig) -> Result<ResolvedCommand>`
- [ ] 1.3 Define the `Input` enum (`Text(String)` | `Audio(Vec<u8>)`) and the `ResolvedCommand` / `Command` types mirroring the six tool calls
- [ ] 1.4 Add dependencies to `radiobox-voice/Cargo.toml`: `reqwest` (json), `serde`, `serde_json`, `base64`, `tokio`, `anyhow`, `thiserror`, plus the workspace `radiobox-common`
- [ ] 1.5 Verify `cargo build -p radiobox-voice` succeeds

## 2. Ollama client (mac-studio)

- [ ] 2.1 Implement `ollama_chat(messages, tools)` hitting `POST http://localhost:11434/v1/chat/completions` with OpenAI-style JSON and a configurable base URL
- [ ] 2.2 Support two user-message shapes: plain text, and multimodal `content: [{type: "input_audio", input_audio: {data, format: "wav"}}]`
- [ ] 2.3 Parse the `tool_calls` response into a typed `ToolCall { name, arguments: Value }`; error clearly if the model replies in prose instead of a tool call
- [ ] 2.4 Identify and apply the flag that disables reasoning on `/v1/chat/completions` — try `reasoning_effort: "low"`, top-level `think: false`, a system-prompt instruction, and any Ollama-specific option. Record the answer in a code comment and update the change's design.md Open Questions section.
- [ ] 2.5 Set `keep_alive` on requests so the model stays resident between calls (e.g. `"24h"` or `-1`)
- [ ] 2.6 Unit test against a running Ollama with `gemma4:e4b`: text-mode round trip returns a valid tool call

## 3. Tool schema + command types (mac-studio)

- [ ] 3.1 Define the Rust tool-schema constants for all six tools (`play_live_radio`, `play_podcast`, `play_programme`, `search`, `playback_control`, `now_playing`). Each MUST include a `heard_text: string` field.
- [ ] 3.2 Define the `Command` Rust enum mirroring the tool set — each variant carries `heard_text` plus its entity/action fields
- [ ] 3.3 Implement conversion from a parsed `ToolCall` to a `Command` variant, rejecting unknown tool names or missing required fields
- [ ] 3.4 Unit tests: given synthetic tool-call JSON for each variant, assert the correct `Command` is produced

## 4. Entity resolution (mac-studio)

- [ ] 4.1 Implement `resolve_station(name: &str) -> Option<StationId>` using `radiobox-common` mappings — case-insensitive, tolerant of minor variants ("Radio Four", "radio 4", "BBC Radio 4")
- [ ] 4.2 Implement `resolve_podcast(name: &str) -> Option<PodcastId>` over the existing podcast mappings, with fuzzy tolerance for common mis-transcriptions ("Desert Island Disks" → Desert Island Discs)
- [ ] 4.3 Define `ResolvedCommand` as `Command` with entity fields replaced by canonical IDs; unresolved entities surface a typed error naming the offending string and the tool
- [ ] 4.4 Unit tests cover alias resolution, case-insensitivity, known mis-spellings, and the unresolved-entity error path

## 5. Text-mode CLI (mac-studio)

- [ ] 5.1 Add `radiobox say "<text>"` subcommand in `radiobox-orchestrator/src/main.rs`
- [ ] 5.2 Wire the pipeline: `Input::Text` → `radiobox_voice::intent` → `ResolvedCommand` → existing `resolve::resolve` + `playback::play`
- [ ] 5.3 On unresolved entity or un-understood utterance, exit non-zero with an error message including the `heard_text`
- [ ] 5.4 Manual smoke: `radiobox say "play Radio 4"` → BBC Radio 4 plays in VM (requires VM + VPN up)

## 6. Audio-mode CLI (mac-studio)

- [ ] 6.1 Add `radiobox listen <wav-path>` subcommand
- [ ] 6.2 Read the WAV, base64-encode, send via `Input::Audio` through the same pipeline
- [ ] 6.3 Surface model round-trip duration in verbose/log output
- [ ] 6.4 Manual smoke: `radiobox listen sounds/live-radio/play-radio-4.wav` → BBC Radio 4 plays (Phase 3 gate)

## 7. Test audio corpus (Claude + user)

- [ ] 7.1 Generate the phrase list at `sounds/PHRASES.md` covering: simple live-radio commands (Radio 1/2/3/4/4 Extra/5 Live/6 Music/World Service/Asian Network), conversational wrappings ("Can you put on...", "I want to listen to..."), alias variants ("Radio Four"), podcast requests ("Play Desert Island Discs", "Put on In Our Time", "Play the News Quiz"), programme requests (on-demand non-podcast examples), playback controls ("pause", "stop", "resume", "louder", "turn it down"), now-playing queries ("what's playing", "what am I listening to"), search queries ("search for nature programmes"), and unresolvable cases ("play Station Xyzzy", "what's the weather"). Each line states the utterance verbatim and the expected tool + entity.
- [ ] 7.2 Document the required audio format at `sounds/README.md`: **RIFF WAV, 16 kHz sample rate, 16-bit signed PCM (little-endian), mono, 1–5 seconds per utterance, peak-normalised (no clipping), clean baseline with minimal background noise.** Include ready-to-run conversion commands:
  - macOS: `afconvert -f WAVE -d LEI16@16000 -c 1 input.wav output.wav`
  - ffmpeg: `ffmpeg -i input.wav -ar 16000 -ac 1 -sample_fmt s16 output.wav`
  Also note that Ollama accepts 44.1 kHz as a fallback, but 16 kHz is the canonical target for the corpus.
- [ ] 7.3 Document the naming convention in `sounds/README.md`: `sounds/<category>/<short-kebab-name>.wav`, where category is one of `live-radio`, `podcasts`, `programmes`, `playback-control`, `now-playing`, `search`, `unresolvable`
- [ ] 7.4 **[USER TASK]** Record each phrase from `sounds/PHRASES.md` using the format in 7.2 and the naming convention in 7.3. Save to `sounds/<category>/<name>.wav`. Use a consistent microphone and environment for the baseline set; optional noisy variants can be added under a `sounds/noisy/` sub-tree later.
- [ ] 7.5 Write `sounds/manifest.toml` mapping each recorded file to its expected tool call, expected entity (canonical ID), and ground-truth transcript

## 8. Evaluation harness (mac-studio)

- [ ] 8.1 Implement a cargo integration test at `crates/radiobox-voice/tests/eval_corpus.rs` that loads `sounds/manifest.toml`, runs each file through `intent()`, and asserts tool + resolved entity match
- [ ] 8.2 On mismatch, report: file path, expected tool, actual tool, expected entity, actual entity, and `heard_text`
- [ ] 8.3 Add a transcript-divergence signal: compare emitted `heard_text` to the manifest's ground-truth transcript; log mismatches without failing the test (separates encoder quality from intent errors)
- [ ] 8.4 Add a `radiobox voice-eval` CLI subcommand that runs the same corpus and prints a formatted report (overall pass rate, per-tool pass rate, failing files) for manual runs
- [ ] 8.5 Record first-run baseline numbers in `design.md` under a new "Baseline accuracy" heading

## 9. Latency, warming, operational notes (mac-studio)

- [ ] 9.1 Implement a warmup call on first use (or an explicit `radiobox voice-warmup` subcommand) that issues a minimal chat request to ensure the model is resident
- [ ] 9.2 Measure and log cold-load and warm-path latency for text-mode and audio-mode on the first command of a session
- [ ] 9.3 Confirm warm-path text-mode stays under 1500 ms (spec requirement); capture the measurement in a commit message or the design doc
- [ ] 9.4 Document Ollama prerequisites in `crates/radiobox-voice/README.md`: required model (`ollama pull gemma4:e4b`), daemon endpoint, `keep_alive` behaviour

## 10. Phase 3 gate

- [ ] 10.1 End-to-end smoke: `radiobox listen sounds/live-radio/play-radio-4.wav` (a real user recording from the corpus) → BBC Radio 4 plays in VM
- [ ] 10.2 Run the full eval corpus; record per-tool pass rates; if below an acceptable threshold on simple live-radio and playback-control cases, trigger the design-level decision to fall back to whisper-rs + text-only Gemma
- [ ] 10.3 Update `openspec/changes/radiobox-voice-gemma4/tasks.md` with follow-ups discovered during implementation; prepare the change for archive once the gate is passed
