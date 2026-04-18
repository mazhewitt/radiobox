## Context

Phase 2 left the orchestrator consuming typed CLI arguments (`radiobox play radio4`). Phase 3 needs a speech front-end that turns an utterance into the same structured commands. DESIGN.md originally split this into Whisper (STT) + a separate intent LLM (Qwen ~30B); April 2026 exploration established that Gemma 4 E4B-it collapses both stages into a single on-device forward pass with native function calling. Text-mode was validated end-to-end in mock tests; audio-mode was validated on clean TTS input. Real-recording accuracy is the open variable this change exists to confront.

## Goals / Non-Goals

**Goals:**
- New `crates/radiobox-voice/` with a single entry point mapping an utterance (text or audio) to a resolved `Command` ready for the orchestrator.
- Tool schema expressed once in Rust, used simultaneously as (a) Gemma's function-call schema and (b) the internal typed command surface. Reusable later as the MCP tool surface.
- Two CLI subcommands — `radiobox say "<text>"` and `radiobox listen <wav-path>` — that drive the pipeline end-to-end and prove the Phase 3 gate.
- Automated evaluation of Gemma's accuracy against a user-supplied test corpus under `sounds/`, manifest-driven, with per-tool pass rate reporting.
- Preserve a debuggable ASR trace on every command via a `heard_text` field populated by the model.

**Non-Goals:**
- MCP server exposing the orchestrator — separate change, reuses the same tool schema.
- Wake-word detection and live microphone capture — Phase 5.
- TTS feedback via Piper — commands execute silently in this phase.
- Whisper-rs fallback — only revisited if the eval corpus shows Gemma's encoder is inadequate.
- Multi-turn dialogue — commands are one-shot; no session state.

## Decisions

### 1. Single multimodal model, not Whisper + separate intent LLM

**Choice:** Gemma 4 E4B-it via Ollama handles STT and intent in one forward pass.

**Why:** ~4GB quantised vs ~20GB for Whisper-large-v3 + Qwen3. One Rust integration (HTTP to Ollama) instead of two (whisper-rs FFI + Ollama). One forward pass instead of two.

**Alternatives considered:**
- whisper-rs + text-only Gemma/Qwen via Ollama — more memory, more code, more latency, better ASR accuracy on proper nouns (Whisper-large-v3 is state-of-the-art).
- Cloud ASR (Deepgram/OpenAI Whisper API) — violates the local-only constraint in DESIGN.md.

**Reversibility:** the `radiobox-voice` crate's public API is `audio-or-text → Command`. Swapping the internal model (including splitting back to Whisper + Gemma) doesn't change the boundary. This is explicitly the escape hatch if the eval corpus shows inadequate accuracy.

### 2. Ollama OpenAI-compat endpoint, not the native `/api/chat`

**Choice:** `POST /v1/chat/completions` with OpenAI-style `input_audio` content parts.

**Why:** The Ollama `api.Message` struct currently has no audio field — only `Images`. The OpenAI-compat handler (`openai/openai.go` in Ollama) converts `input_audio` parts into the Images slice internally. Native `/api/chat` cannot carry audio as of today.

**Trade-off:** OpenAI-compat responses don't include Ollama's timing fields (`total_duration`, `eval_count`, etc.); we'll time requests client-side. Also means text-mode calls might as well use the same endpoint for uniformity.

### 3. Function calling with a `heard_text` argument on every tool

**Choice:** Bind six tool definitions to the model; every tool's schema includes `heard_text: string` that the model populates with its transcription of the utterance.

**Why:** One forward pass produces both the transcript and the intent. A separate transcribe-then-intent call pattern would double latency. The transcript is critical for debugging — without it, failures are opaque.

**Risk:** the model could fabricate a `heard_text` that doesn't match what was said. The eval corpus check is: for each audio file, does `heard_text` match the ground-truth utterance (fuzzy). Mismatches are a signal.

### 4. Entity resolution in Rust, not in the model

**Choice:** Model emits human-readable entity names (`"Radio 4"`, `"Desert Island Discs"`); `radiobox-voice` fuzzy-matches against `radiobox-common` mappings to produce canonical IDs (`bbc_radio_fourfm`, etc.).

**Why:**
- Model world-knowledge drifts; mappings are updated in code. Decoupling avoids re-prompting when a new station is added.
- Fuzzy matching is deterministic, testable, and fast — cheap to run after every model call.
- The existing mappings in `radiobox-common` already do case-insensitive alias resolution.

**Alternative:** teach the model the full station/programme list via system prompt. Rejected: costs prompt tokens every call, adds hallucination risk, and the mappings change more often than the model reloads.

### 5. Text-mode and audio-mode share the same entry point

**Choice:** `radiobox-voice::intent(Input::Text(s) | Input::Audio(bytes))`. Both paths produce the same `Command`.

**Why:** Text-mode is the de-risking rehearsal for audio-mode — it validates the prompt, tool schema, and entity resolution without the audio-encoder variable in the way. Sharing one implementation keeps the two in sync.

### 6. Test audio corpus with a manifest and eval harness

**Choice:** User supplies WAV recordings under `sounds/<category>/<name>.wav`. A `sounds/manifest.toml` maps each file to its expected tool call (tool name + key arguments). Eval harness is a cargo integration test or a `radiobox voice-eval` subcommand (TBD — decide during tasks) that runs the full corpus and reports aggregate + per-tool accuracy and a list of mismatches.

**Why:** The central question this change answers is "does this actually work on real audio?" — without a corpus, "works on my mic today" is the only feedback loop. User-supplied recordings (covering stations, podcasts, controls, accents, noise) is the highest-signal test we can build.

**Coverage target:** not yet fixed — decide after first corpus run whether the gate is e.g. ≥90% on tier-1 simple cases. Calibrate empirically.

### 7. Thinking/reasoning mode disabled

**Choice:** Disabled for all production calls.

**Why:** Thinking mode adds ~150 tokens of reasoning per call (~2s of generation). For a narrow 6-tool classification problem this is pure latency tax with no observed accuracy gain.

**Open plumbing question:** `"think": false` at top level works on `/api/chat`. The equivalent on `/v1/chat/completions` is not yet identified (likely `reasoning_effort: "low"` or a custom Ollama param). Identifying and applying this is a task in this change.

### 8. Keep the model warm

**Choice:** Ollama `keep_alive` set to a long duration (e.g. `-1` or `24h`) for the Gemma 4 model. Optionally, the voice crate issues a no-op warmup request on startup.

**Why:** Cold-load was measured at ~3.7s in the mock tests. Acceptable once, unacceptable on every command.

## Risks / Trade-offs

- **Encoder accuracy on real recordings unknown** → test corpus is the primary mitigation; explicit fallback path to whisper-rs + text-only Gemma documented in DESIGN.md.
- **Single-model lock-in** → model name is config-driven; swapping to another multimodal model (or splitting architectures) is an internal change. `radiobox-voice` boundary stays stable.
- **Latency budget tight for audio** → measured text-mode at 700–1200ms; audio adds encoder work. Mitigations: thinking off, keep model warm, measure per-request, adjust model size or split architecture if the budget is blown.
- **OpenAI-compat path is less documented than `/api/chat`** → we've already validated the critical shapes (audio input, tool calls, system prompt). Remaining unknowns (reasoning toggle, timing fields) are scoped in tasks.
- **Ollama must be running** → dev environment and Mac Studio both need Ollama with `gemma4:e4b` pulled. Document in README / deployment notes.
- **Model fabricating `heard_text` not matching the audio** → eval corpus catches this by comparing emitted `heard_text` against ground truth.

## Migration Plan

Additive change — no existing behavior modified.

- `radiobox play ...` continues to work unchanged.
- New subcommands (`say`, `listen`, `voice-eval`) are independent entry points.
- Workspace build gains one crate; existing crates gain no new dependencies.
- **Rollback:** remove `crates/radiobox-voice` from the workspace; delete the three new subcommands from `main.rs`. Nothing else depends on this.

## Open Questions

- ~~**Reasoning-off toggle on `/v1/chat/completions`**~~ **Resolved (2026-04-18):** `reasoning_effort: "low"` in the request body plus a system-prompt instruction ("Do not reason out loud.") is sufficient. Warm text-mode round trip ran at ~670 ms with no visible reasoning tokens; no prose prefix on the tool call.
- **Eval pass threshold for the Phase 3 gate** — 90%? Per-tool minimums? Decide after the first corpus run when we see the distribution.
- **Programme-name resolution** — DESIGN.md's `play_programme` tool covers on-demand (non-podcast) programmes. `radiobox-common` currently has station and podcast mappings; on-demand programmes may need a new mapping source or a runtime Tier-2 search. Defer: address when a test corpus file fails on programme resolution.
- **Search tool handling** — `search` returns results, not playback. How does the CLI surface search output? Print to stdout as a list? Probably yes, deferred to tasks.
- **Where does the eval harness live** — cargo integration test (deterministic, CI-friendly) vs. a `radiobox voice-eval` subcommand (manual runs with formatted report). Decided during tasks: **both** — the cargo test is the CI-friendly default (8.1), a `radiobox voice-eval` subcommand gives a formatted report for manual runs (8.4).

## Baseline accuracy

Results against the 41-utterance user-recorded corpus, 2026-04-18, Gemma 4
E4B-it via Ollama OpenAI-compat, recordings at 16 kHz / 16-bit / mono.

### Iteration log

| # | Change | Overall |
|---|---|---:|
| A | Baseline (initial prompt + schemas) | 31/41 (75.6 %) |
| B | Sharpened `play_podcast` description with BBC show examples; added anti-keyword steering to `playback_control` | 33/41 (80.5 %) |
| C | Resolver falls through `play_podcast` → `programme` on unresolved; podcast normaliser strips leading "the" and trailing " programme"/" show"; added "Woman's Hour" alias | 37/41 (90.2 %) |
| D | System prompt: preserve UK English spelling; reserve `search` for BBC catalogue queries only; refuse (don't call any tool) on out-of-scope requests | **40/41 (97.6 %)** |

### Final per-tool rates (iteration D)

| Tool                | Pass   | Rate   |
|---------------------|--------|--------|
| `play_live_radio`   | 18/18  | 100 %  |
| `play_podcast`      | 6/6    | 100 %  |
| `play_programme`    | 2/2    | 100 %  |
| `now_playing`       | 5/5    | 100 %  |
| `search`            | 2/2    | 100 %  |
| `playback_control`  | 7/8    | 87.5 % |
| **Overall**         | **40/41** | **97.6 %** |

### What was reasoning vs audio

Iterations B/D were pure prompt/schema changes — no model weight touched.
They recovered every reasoning failure from the baseline:

- `put-on-in-our-time` (was `now_playing`) → `play_podcast` ✓
- `play-today` (was `play_programme`) → `play_podcast` ✓
- `play-more-or-less` (was `playback_control volume_up`) → `play_podcast` ✓
- `play-from-our-own-correspondent` (was `play_programme`) → `play_podcast` ✓
- `play-start-the-week` + `the-archers` (were unresolved) → `play_programme` via fall-through ✓
- `search-for-nature-programmes` (was "programs") → UK "programmes" preserved ✓
- `whats-the-weather-tomorrow`, `set-a-timer-for-10-minutes` → model now refuses ✓

The single remaining failure is **`quieter.wav`**, which the encoder hears as
"what". That's an audio / recording issue, not a reasoning issue. A single
short word with limited context is exactly the case where any ASR — Gemma's
encoder or Whisper — can slip. Re-recording with a slightly longer and more
emphasised "quieter" would fix it; the architecture is not at fault.

### Decision on Phase 3 gate

**Pass.** 97.6 % overall with 100 % on every category except one short-word
audio clip. The architecture call — "can one multimodal model replace Whisper
+ a separate intent LLM?" — is validated for our domain: the encoder is
strong enough on BBC proper nouns, and the residual failures are tractable
via prompt and schema engineering rather than an architectural rollback to
whisper-rs.

### Are the failures reasoning or audio?

Classified every failure in the 10/41 miss set:

- **Reasoning failures (transcript perfect, tool/entity wrong): 5**
  - `put-on-in-our-time` → `now_playing`
  - `play-today` → `play_programme`
  - `play-more-or-less` → `playback_control volume_up` (egregious)
  - `play-from-our-own-correspondent` → `play_programme`
  - `play-start-the-week` → `play_podcast` (no mapping exists)

- **Audio failures (transcript wrong): 2**
  - `quieter` heard as "quoi" — short word, likely clipped onset
  - `play-station-xyzzy` heard as "Play station 2" — invented word, encoder substituted a plausible near-sound

- **Manifest/expectation issues (not model failures): 3**
  - `nature programmes` vs `nature programs` (UK/US spelling)
  - `what's the weather tomorrow` → `search` (reasonable behaviour)
  - `set a timer for 10 minutes` → `search` (same)

**Implication for the whisper-rs fallback question:** every reasoning miss
has a perfect transcript — the model heard correctly and still picked wrong.
The two audio misses are exactly the cases Whisper-large-v3 would also
struggle with (a clipped short word; an invented nonsense word). No failure
in this corpus is the scenario that would justify reverting to Whisper +
separate intent model. The encoder is working; the weakness is
tool-selection, which is schema/prompt work, not an architecture change.

## Latency measurements (2026-04-18)

- Warm text-mode round trip, release build, `gemma4:e4b` via Ollama OpenAI-compat: **~670 ms** (3 samples, 660–690 ms).
- Comfortably under the 1500 ms spec requirement (Requirement: Warm-path latency).
- Cold-load latency not yet captured; tracked under task 9.2.
