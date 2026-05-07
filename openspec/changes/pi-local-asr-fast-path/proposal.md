## Why

The dominant cost in the wake-to-audio path is `voice.intent` (Ollama/Gemma multimodal): 2.0–2.2s warm, 7.5–10.3s cold. The cold-path figure happened any time the Mac Studio's Ollama keep_alive expired between requests, and even after deploying `keep_alive: "24h"` (Slice 2 follow-up), every routine command still pays a ~2s LAN round-trip to a multimodal LLM to recognise utterances that are, in practice, drawn from a small closed set: ten live stations and four playback verbs ("stop", "pause", "louder", "softer"). The next planned mitigation — speaking a "Sure…" thinking phrase to mask the gap — papers over the latency rather than removing it.

The current architecture also couples routine playback to:
- the inference host's availability (Mac Studio reachable; Ollama warm; gemma4:e4b not in its [silent-refusal mode](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_voice_audio_refusal.md))
- Gemma's audio encoder being adequate on real far-field mic input (per [DESIGN.md:132](../../../design/DESIGN.md), the documented fallback is splitting STT from intent)

This change pulls that documented fallback forward and adds a deterministic regex shortcut on top: most utterances never leave the Pi. It targets Phase 3+ on the satellite (Raspberry Pi 5, 16GB, no AI HAT) and orchestrator (VM/laptop). No content tiers or VPN paths are touched.

## What Changes

- **NEW (satellite):** Add a Moonshine Tiny ONNX runtime to `radiobox-wakeword` that performs on-device ASR after wake. Model warmed at process start. CPU-only inference on Pi5; no AI HAT required. Expected inference latency ≤400ms on a 2s clip.
- **NEW (satellite):** Replace the fixed 4000ms post-wake capture window ([wakeword.py:43](../../../satellite/src/wakeword.py)) with VAD-based endpointing (silero-vad-onnx or webrtcvad). Trailing-silence threshold ~300ms. Short commands ("stop") finalise in ~700ms instead of 4000ms.
- **NEW (satellite):** Deterministic regex/grammar matcher derived from `radiobox-common` station and verb tables. Grammar covers the closed set: live stations (R1–R6, World Service, Asian Network, etc.), playback verbs, volume verbs. Match requires both a verb token AND a known entity token (or a verb-only command for stop/pause). No partial matches play wrong content — anything ambiguous falls through.
- **NEW (orchestrator HTTP):** Add `POST /dispatch { tool, params, transcript }` (pre-resolved tool call from the fast path) and `POST /listen/text { transcript, source }` (transcript-only). Extend the existing `POST /listen` to accept an optional `transcript` form-field so the slow audio+text path can pass Moonshine's interpretation alongside the WAV. The transcript field on `/listen` is additive and backward-compatible — clients that don't supply it get today's audio-only behaviour.
- **MODIFIED (satellite dispatch):** Four-tier escalation, decided on the Pi:
  - Wake fires → VAD captures → Moonshine transcribes →
    - **Tier 1 (fast):** Moonshine confident AND regex matches → POST `/dispatch` with the resolved tool call. Skips Ollama entirely. Target ~1.0–1.4s wake-to-audio.
    - **Tier 2 (text):** Moonshine confident, regex misses → POST `/listen/text` with the transcript. Orchestrator routes to text-only Gemma. Target ~2.5–3.0s.
    - **Tier 3 (audio + text):** Moonshine low-confidence OR Tier 2 returns null/refusal → POST `/listen` with WAV **plus** transcript. Orchestrator routes to multimodal Gemma with the transcript injected as a system/context hint. Target ~3.0–3.5s; primary benefit is robustness on accents, names, and ambiguous homophones, plus suppression of [Gemma's silent-refusal mode](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_voice_audio_refusal.md).
    - **Tier 4 (crash fallback):** Moonshine process unavailable / VAD never endpoints → POST `/listen` with WAV only. Today's path, kept as a strict-crash fallback. Vestigial once Moonshine is stable.
- **MODIFIED (orchestrator voice):** Add two new intent paths alongside the existing audio-only multimodal path:
  - **Text-only Gemma:** transcript → tool call. Faster than multimodal; used when ASR is confident.
  - **Audio + transcript multimodal Gemma:** existing `input_audio` content part plus a transcript hint in the user/system message. Token cost is negligible (~50 tokens for a typical command) and the prime is expected to suppress silent refusals as a side effect.
  - Both reuse the existing tool schemas and `execute_voice_play` / `execute_voice_post_action` plumbing.
- **OPEN QUESTION (informs Tier 3 trigger):** Does the Moonshine Tiny ONNX export expose per-token log-probs or an utterance-level confidence score? If yes, the Tier 2 → Tier 3 trigger is "Moonshine confidence below threshold OR Tier 2 returned no clear tool call." If no, the trigger is just "Tier 2 returned null/refusal," which adds a serial round-trip in the worst case but is still strictly better than today's audio-only path. Resolve during the spike (see Risk/spike below).
- **NEW (observability):** Add `wake.asr` (Moonshine inference + confidence if available), `wake.endpoint` (VAD silence detected), `wake.regex` (grammar match attempt + confidence), `orch.intent.text` (text-only Gemma), and `orch.intent.audio_text` (multimodal + transcript hint) spans to the existing `radiobox.span/v1` pipeline. New `rank_path` values: `regex_fast_path`, `text_only`, `audio_with_transcript`, `audio_only_fallback` — every turn carries the tier it was served by, so we can measure tier-mix in production.
- **MODIFIED (containers):** `radiobox-wakeword` Quadlet image grows by ~80MB (Moonshine ONNX) + ~20MB (silero-vad ONNX) + onnxruntime ARM64 wheel. Single Python service still owns wake + ASR + endpointing — not a new container.
- **NON-GOAL:** This change does not retire the Gemma multimodal path. It remains the canonical handler for on-demand programmes ("play Desert Island Discs", "play that show about gardens"), accents/noise that defeat the regex grammar, and any utterance that isn't a fixed-set command — but it now usually receives a transcript hint alongside the audio. Routing decisions are made on the Pi.
- **NON-GOAL:** No changes to content tiers, VPN, resolver, MCP tool surface, or playback contract. The fast path produces the same `play_live_radio` / `playback_control` tool calls the slow path produces today; the resolver cannot tell which path served them.

## Capabilities

### New Capabilities

- `voice-fast-path` — A new capability covering on-device ASR + deterministic grammar matching for closed-set commands. Defines the regex-grammar contract, confidence floor, and fallback behaviour. Lives on the satellite.

### Modified Capabilities

- `speech-understanding` — Gains a "deterministic fast path" scenario, a "transcript-only intent" scenario, and an "audio + transcript intent" scenario alongside the existing audio-only scenario (now demoted to crash fallback). Routing rules added: confident transcript + regex match → fast path; confident transcript + regex miss → text-only Gemma; low-confidence transcript OR text-only Gemma null/refusal → multimodal Gemma with transcript hint; Moonshine unavailable → audio-only Gemma (today's path).
- `wake-word-and-capture` (or whatever the current satellite spec is named) — Capture window changes from fixed-duration to VAD-endpointed. Service responsibilities expand from "capture WAV, POST /listen" to "capture, transcribe, attempt fast-path match, dispatch to the correct orchestrator endpoint."
- `latency-observability` — New span types added; `rank_path` enum extended.

## Impact

- **Code:**
  - `satellite/src/wakeword.py` — VAD endpointing, Moonshine inference, regex matcher, dispatch router. Largest single file change in this proposal.
  - `satellite/src/grammar.py` (new) — regex grammar generated from a station/verb manifest; pure function, easy to unit test.
  - `satellite/pyproject.toml` — add `onnxruntime`, `silero-vad-onnx` (or `webrtcvad`), bundled Moonshine + VAD ONNX assets.
  - `satellite/Containerfile` — bake Moonshine + VAD ONNX into the image.
  - `crates/radiobox-orchestrator/src/http.rs` — `/listen/text` and `/dispatch` handlers; extend `/listen` with optional transcript field; all four share `execute_voice_play` / `execute_voice_post_action`.
  - `crates/radiobox-voice/src/lib.rs` — text-only intent path (transcript → tool call) and audio+transcript multimodal path (existing audio path with a transcript message added). Both reuse existing tool schemas.
  - `crates/radiobox-common/` — expose canonical station-name → ID and verb tables in a shape the satellite grammar generator can consume (JSON manifest checked into the repo, generated from the Rust source of truth so the two never drift).
- **APIs / external surface:**
  - Orchestrator HTTP gains `/listen/text` and `/dispatch`. `/listen` extended with optional `transcript` form-field (additive, backward-compatible).
  - No MCP tool changes; no resolver contract changes.
  - Wakeword → orchestrator wire format gains two new endpoints plus the optional `transcript` field on the existing one.
- **Tests / fixtures:**
  - Satellite unit tests for the grammar matcher (`tests/test_grammar.py`): each station name and verb form, including punctuation, plurals, "BBC Six Music" / "6 Music" / "six music" variants.
  - Satellite integration test for VAD endpointing (synthetic silence-tail fixture).
  - Satellite integration test that a fixture WAV "Hey Jarvis play Radio 4" routes to `/dispatch` with `tool: "play_live_radio", params: { name: "bbc_radio_fourfm" }`.
  - Satellite integration test that a fixture WAV "play Desert Island Discs" routes to `/listen/text` (no regex match, falls through).
  - Satellite integration test for the Tier 2 → Tier 3 escalation: synthesise a `/listen/text` response that returns a refusal/null tool call; assert the satellite (or orchestrator-side router, wherever the escalation lives) re-issues the request to multimodal-with-transcript and the final tool call matches the expected one.
  - Orchestrator unit test for `/dispatch` round-tripping to the resolver via `execute_voice_play`.
  - Orchestrator unit test for `/listen/text` taking a transcript and producing the same tool call as `/listen` produces today.
  - Orchestrator unit test for `/listen` with transcript hint: assert the transcript is injected into the prompt context and a previously-refused fixture (the one in the silent-refusal memory) now produces a tool call.
  - Voice eval corpus: re-run existing audio fixtures through both text-only and audio+transcript paths; assert the same tool calls.
  - UTM e2e: extend `wakeword-fixture-e2e.sh` with a fast-path fixture.
- **Deployment:** Wakeword container redeployed to Pi via Podman/Quadlet (and to UTM for parity). Image grows ~100MB; Pi5 16GB has the headroom. Provisioning unchanged.
- **Dependencies:**
  - Add: `onnxruntime` (ARM64), Moonshine Tiny ONNX assets (~80MB, Apache 2.0 / MIT — verify before merge), silero-vad-onnx or webrtcvad.
  - Remove: none.
  - No new LAN dependencies. No new container.
- **Risk / spike before committing the full change:**
  1. Validate Moonshine Tiny accuracy on real ReSpeaker XVF3800 input (already ordered, see [hardware memory](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_hardware_respeaker_xvf3800.md)) with a 50-utterance corpus covering the ten BBC stations, the four verbs, and a handful of accents. Word-error rate on closed-set grammar tokens > ~5% → reconsider before building out the orchestrator endpoints.
  2. Confirm whether Moonshine Tiny ONNX exposes per-utterance confidence (log-probs or a usable proxy). The answer determines the Tier 2 → Tier 3 trigger and is on the critical path for routing logic.
  3. Confirm Gemma 4 E4B-it accepts both audio and a transcript hint in the same turn without producing strange behaviour (e.g. echoing the transcript instead of generating a tool call). One quick smoke test against the Mac Studio Ollama instance answers this.

## Latency budget (target)

```
Tier 1 — fast path (Moonshine confident + regex hit):
  wake confirmed              0ms
  VAD trailing silence      ~300ms
  Moonshine inference       ~250ms
  regex + dispatch            ~5ms
  orchestrator → resolver    ~20ms
  resolver MediaSelector +  400-800ms  (Tier 2 content, unchanged)
    mpv first audio
                            ─────
  total                     ~1.0-1.4s

Tier 2 — text-only Gemma (Moonshine confident, regex miss):
  ... + text-only Gemma     ~800-1200ms  (vs 2000-2200ms multimodal)
  total                     ~2.5-3.0s

Tier 3 — multimodal Gemma + transcript hint
       (low-confidence ASR or Tier 2 returned null/refusal):
  ... + audio+text Gemma    ~2000-2400ms (multimodal cost + ~50 tokens)
  total                     ~3.0-3.5s

Tier 4 — audio-only fallback (Moonshine unavailable):
  unchanged from today.
```

Compare today's warm baseline of 2.0–2.5s for every utterance, and 7.5–10.3s on cold-start. Tier 1 covers the dominant utterance class; the cold-start cliff disappears for it entirely. Tier 3 is strictly more robust than today's audio-only path (transcript hint is free signal) and is expected to suppress the silent-refusal failure mode.
