## 1. Crate scaffolding (mac-studio)

- [x] 1.1 Add `crates/radiobox-voice` to the workspace `Cargo.toml` members list
- [x] 1.2 Scaffold the crate with `lib.rs` exposing the public entry point: `pub async fn intent(input: Input, cfg: &VoiceConfig) -> Result<ResolvedCommand>`
- [x] 1.3 Define the `Input` enum (`Text(String)` | `Audio(Vec<u8>)`) and the `ResolvedCommand` / `Command` types mirroring the six tool calls
- [x] 1.4 Add dependencies to `radiobox-voice/Cargo.toml`: `reqwest` (json), `serde`, `serde_json`, `base64`, `tokio`, `anyhow`, `thiserror`, plus the workspace `radiobox-common`
- [x] 1.5 Verify `cargo build -p radiobox-voice` succeeds

## 2. Ollama client (mac-studio)

- [x] 2.1 Implement `ollama_chat(messages, tools)` hitting `POST http://localhost:11434/v1/chat/completions` with OpenAI-style JSON and a configurable base URL
- [x] 2.2 Support two user-message shapes: plain text, and multimodal `content: [{type: "input_audio", input_audio: {data, format: "wav"}}]`
- [x] 2.3 Parse the `tool_calls` response into a typed `ToolCall { name, arguments: Value }`; error clearly if the model replies in prose instead of a tool call
- [x] 2.4 Identify and apply the flag that disables reasoning on `/v1/chat/completions`. Resolved: `reasoning_effort: "low"` + a system-prompt instruction ("Do not reason out loud."). Recorded in `src/ollama.rs` and `design.md` Open Questions.
- [x] 2.5 Set `keep_alive` on requests so the model stays resident between calls (e.g. `"24h"` or `-1`)
- [x] 2.6 Unit test against a running Ollama with `gemma4:e4b`: text-mode round trip returns a valid tool call (see `tests/live_ollama.rs`; `cargo test -p radiobox-voice --test live_ollama -- --ignored`)

## 3. Tool schema + command types (mac-studio)

- [x] 3.1 Define the Rust tool-schema constants for all six tools (`play_live_radio`, `play_podcast`, `play_programme`, `search`, `playback_control`, `now_playing`). Each MUST include a `heard_text: string` field.
- [x] 3.2 Define the `Command` Rust enum mirroring the tool set — each variant carries `heard_text` plus its entity/action fields
- [x] 3.3 Implement conversion from a parsed `ToolCall` to a `Command` variant, rejecting unknown tool names or missing required fields
- [x] 3.4 Unit tests: given synthetic tool-call JSON for each variant, assert the correct `Command` is produced

## 4. Entity resolution (mac-studio)

- [x] 4.1 Implement `resolve_station(name: &str) -> Option<StationId>` using `radiobox-common` mappings — case-insensitive, tolerant of minor variants ("Radio Four", "radio 4", "BBC Radio 4")
- [x] 4.2 Implement `resolve_podcast(name: &str) -> Option<PodcastId>` over the existing podcast mappings, with fuzzy tolerance for common mis-transcriptions ("Desert Island Disks" → Desert Island Discs)
- [x] 4.3 Define `ResolvedCommand` as `Command` with entity fields replaced by canonical IDs; unresolved entities surface a typed error naming the offending string and the tool
- [x] 4.4 Unit tests cover alias resolution, case-insensitivity, known mis-spellings, and the unresolved-entity error path

## 5. Text-mode CLI (mac-studio)

- [x] 5.1 Add `radiobox say "<text>"` subcommand in `radiobox-orchestrator/src/main.rs`
- [x] 5.2 Wire the pipeline: `Input::Text` → `radiobox_voice::intent` → `ResolvedCommand` → existing `resolve::resolve` + `playback::play` (via `voice_bridge.rs`)
- [x] 5.3 On unresolved entity or un-understood utterance, exit non-zero with an error message including the `heard_text`
- [ ] 5.4 Manual smoke: `radiobox say "play Radio 4"` → BBC Radio 4 plays in VM (requires VM + VPN up — path verified to Tier-3 browser call; awaits VM smoke)

## 6. Audio-mode CLI (mac-studio)

- [x] 6.1 Add `radiobox listen <wav-path>` subcommand
- [x] 6.2 Read the WAV, base64-encode, send via `Input::Audio` through the same pipeline
- [x] 6.3 Surface model round-trip duration in verbose/log output (`voice[audio] Nms — heard: ...`)
- [ ] 6.4 Manual smoke: `radiobox listen sounds/live-radio/play-radio-4.wav` → BBC Radio 4 plays (Phase 3 gate) — awaits user recording + VM

## 7. Test audio corpus (Claude + user)

- [x] 7.1 Generate the phrase list at `sounds/PHRASES.md` covering: simple live-radio commands (Radio 1/2/3/4/4 Extra/5 Live/6 Music/World Service/Asian Network), conversational wrappings ("Can you put on...", "I want to listen to..."), alias variants ("Radio Four"), podcast requests ("Play Desert Island Discs", "Put on In Our Time", "Play the News Quiz"), programme requests (on-demand non-podcast examples), playback controls ("pause", "stop", "resume", "louder", "turn it down"), now-playing queries ("what's playing", "what am I listening to"), search queries ("search for nature programmes"), and unresolvable cases ("play Station Xyzzy", "what's the weather"). Each line states the utterance verbatim and the expected tool + entity.
- [x] 7.2 Document the required audio format at `sounds/README.md`: **RIFF WAV, 16 kHz sample rate, 16-bit signed PCM (little-endian), mono, 1–5 seconds per utterance, peak-normalised (no clipping), clean baseline with minimal background noise.** Include ready-to-run conversion commands:
  - macOS: `afconvert -f WAVE -d LEI16@16000 -c 1 input.wav output.wav`
  - ffmpeg: `ffmpeg -i input.wav -ar 16000 -ac 1 -sample_fmt s16 output.wav`
  Also note that Ollama accepts 44.1 kHz as a fallback, but 16 kHz is the canonical target for the corpus.
- [x] 7.3 Document the naming convention in `sounds/README.md`: flat `sounds/<short-kebab-name>.wav` (category lives in the manifest, not the path)
- [x] 7.4 **[USER TASK]** Recorded 41 phrases at 16 kHz / 16-bit / mono per the format spec. Flat layout.
- [x] 7.5 Write `sounds/manifest.toml` mapping each recorded file to its expected tool call, expected entity (canonical ID), and ground-truth transcript

## 8. Evaluation harness (mac-studio)

- [x] 8.1 Implement a cargo integration test at `crates/radiobox-voice/tests/eval_corpus.rs` that loads `sounds/manifest.toml`, runs each file through `intent()`, and asserts tool + resolved entity match (ignored until 7.4/7.5 populate the corpus)
- [x] 8.2 On mismatch, report: file path, expected tool, actual tool, expected entity, actual entity, and `heard_text` (`eval::Report::print`)
- [x] 8.3 Add a transcript-divergence signal: compare emitted `heard_text` to the manifest's ground-truth transcript; log mismatches without failing the test (separates encoder quality from intent errors)
- [x] 8.4 Add a `radiobox voice-eval` CLI subcommand that runs the same corpus and prints a formatted report (overall pass rate, per-tool pass rate, failing files) for manual runs
- [x] 8.5 Record first-run baseline numbers in `design.md` under "Baseline accuracy" — overall 31/41 (75.6 %); `play_live_radio` 94.4 %, `playback_control` 87.5 %, `play_podcast` weak at 33 % (tool-selection issue, not ASR)

## 9. Latency, warming, operational notes (mac-studio)

- [x] 9.1 Implement a warmup call on first use (or an explicit `radiobox voice-warmup` subcommand) that issues a minimal chat request to ensure the model is resident
- [x] 9.2 Measure and log cold-load and warm-path latency for text-mode and audio-mode on the first command of a session (cold ~3.7s, warm text ~670ms, warm audio ~960ms — see design.md Latency measurements)
- [x] 9.3 Confirm warm-path text-mode stays under 1500 ms (spec requirement); capture the measurement in a commit message or the design doc (captured in `design.md` Latency measurements section)
- [x] 9.4 Document Ollama prerequisites in `crates/radiobox-voice/README.md`: required model (`ollama pull gemma4:e4b`), daemon endpoint, `keep_alive` behaviour

## 10. Phase 3 gate

- [ ] 10.1 End-to-end smoke: `radiobox listen sounds/play-radio-4.wav` → BBC Radio 4 plays in VM (blocked on VM+VPN up)
- [x] 10.2 Ran the full eval corpus. `play_live_radio` 94.4 %, `playback_control` 87.5 % — above any reasonable gate threshold for the Phase 3 tier-1 surface. **Decision: do not fall back to whisper-rs.** Encoder correctly transcribes proper nouns; the 6/41 real failures are tool-selection (podcast vs programme) not ASR, and are addressable via prompt/schema iteration — tracked as follow-ups below.
- [ ] 10.3 Follow-ups discovered during implementation:
  - **Podcast vs programme disambiguation (priority).** The model routes BBC podcast requests to `play_programme` (e.g. "Play From Our Own Correspondent", "Play the Today programme"). Fix options: (a) sharpen tool descriptions with explicit BBC podcast examples, (b) merge the two tools and let the resolver decide, (c) have the resolver try podcast-then-programme for any `play_*` variant and only fail if both miss.
  - **Widen the comparator.** Pass "nature programmes" ≈ "nature programs" (UK/US); currently eval does case-insensitive equality.
  - **Relax unresolvable expectations.** Routing "what's the weather tomorrow" to `search` is reasonable; manifest expectation should allow tool `search` OR `NoToolCall`.
  - **Audio re-record: `quieter.wav`.** Heard as "quoi" — re-record with slightly more emphasis, or add the short-word case to the `noisy/` variants later.
  - **"Play Start the Week"** — model picks `play_podcast`, but the programme isn't in `radiobox-common` podcast mappings yet. Either add it, or fold into the priority fix above.
  - **Transcript divergences are cosmetic** ("Radio 1" vs "Radio One", "Radio Four" vs "Radio 4"). No action needed; they confirm the encoder is healthy.

  Prepare the change for archive once the priority fix has landed and been re-evaluated against the corpus.
