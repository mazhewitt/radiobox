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
- **NEW (orchestrator HTTP):** Add `POST /listen/text { transcript, source }` accepting an already-transcribed utterance, plus `POST /dispatch { tool, params, transcript }` accepting a pre-resolved tool call. The fast path uses the latter; the slow path uses the former. The existing `POST /listen` (audio in) remains for fallback and dev-replay.
- **MODIFIED (satellite dispatch):**
  - Wake fires → VAD captures → Moonshine transcribes →
    - Regex matches with confidence → POST `/dispatch` with the resolved tool call (skips Ollama entirely).
    - No regex match → POST `/listen/text` with the transcript (orchestrator routes to Gemma text-only intent).
    - Moonshine fails / VAD never endpoints → POST `/listen` with the WAV (today's path).
- **MODIFIED (orchestrator voice):** Add a text-only Gemma intent path alongside the existing multimodal path. Reuses the same tool schemas; replaces the `input_audio` content part with a transcript message. Faster than multimodal even on the slow path.
- **NEW (observability):** Add `wake.asr` (Moonshine inference), `wake.endpoint` (VAD silence detected), `wake.regex` (grammar match attempt + confidence), and `orch.intent.text` (text-only Gemma) spans to the existing `radiobox.span/v1` pipeline. New `rank_path` value `regex_fast_path` for top-line latency reporting.
- **MODIFIED (containers):** `radiobox-wakeword` Quadlet image grows by ~80MB (Moonshine ONNX) + ~20MB (silero-vad ONNX) + onnxruntime ARM64 wheel. Single Python service still owns wake + ASR + endpointing — not a new container.
- **NON-GOAL:** This change does not retire the Gemma multimodal path. It remains the canonical fallback for on-demand programmes ("play Desert Island Discs", "play that show about gardens"), accents/noise that defeat the regex grammar, and any utterance that isn't a fixed-set command. Routing decisions are made on the Pi.
- **NON-GOAL:** No changes to content tiers, VPN, resolver, MCP tool surface, or playback contract. The fast path produces the same `play_live_radio` / `playback_control` tool calls the slow path produces today; the resolver cannot tell which path served them.

## Capabilities

### New Capabilities

- `voice-fast-path` — A new capability covering on-device ASR + deterministic grammar matching for closed-set commands. Defines the regex-grammar contract, confidence floor, and fallback behaviour. Lives on the satellite.

### Modified Capabilities

- `speech-understanding` — Gains a "deterministic fast path" scenario and a "transcript-only intent" scenario alongside the existing audio-in scenarios. Routing rules added: regex match → fast path; no match → text-only Gemma; ASR failure → audio-in Gemma (today's path).
- `wake-word-and-capture` (or whatever the current satellite spec is named) — Capture window changes from fixed-duration to VAD-endpointed. Service responsibilities expand from "capture WAV, POST /listen" to "capture, transcribe, attempt fast-path match, dispatch to the correct orchestrator endpoint."
- `latency-observability` — New span types added; `rank_path` enum extended.

## Impact

- **Code:**
  - `satellite/src/wakeword.py` — VAD endpointing, Moonshine inference, regex matcher, dispatch router. Largest single file change in this proposal.
  - `satellite/src/grammar.py` (new) — regex grammar generated from a station/verb manifest; pure function, easy to unit test.
  - `satellite/pyproject.toml` — add `onnxruntime`, `silero-vad-onnx` (or `webrtcvad`), bundled Moonshine + VAD ONNX assets.
  - `satellite/Containerfile` — bake Moonshine + VAD ONNX into the image.
  - `crates/radiobox-orchestrator/src/http.rs` — `/listen/text` and `/dispatch` handlers; share `execute_voice_play` / `execute_voice_post_action` with `/listen`.
  - `crates/radiobox-voice/src/lib.rs` — text-only intent path (transcript → tool call), reusing existing tool schemas.
  - `crates/radiobox-common/` — expose canonical station-name → ID and verb tables in a shape the satellite grammar generator can consume (JSON manifest checked into the repo, generated from the Rust source of truth so the two never drift).
- **APIs / external surface:**
  - Orchestrator HTTP gains `/listen/text` and `/dispatch`. `/listen` unchanged.
  - No MCP tool changes; no resolver contract changes.
  - Wakeword → orchestrator wire format gains two new endpoints; old `/listen` POST remains available.
- **Tests / fixtures:**
  - Satellite unit tests for the grammar matcher (`tests/test_grammar.py`): each station name and verb form, including punctuation, plurals, "BBC Six Music" / "6 Music" / "six music" variants.
  - Satellite integration test for VAD endpointing (synthetic silence-tail fixture).
  - Satellite integration test that a fixture WAV "Hey Jarvis play Radio 4" routes to `/dispatch` with `tool: "play_live_radio", params: { name: "bbc_radio_fourfm" }`.
  - Satellite integration test that a fixture WAV "play Desert Island Discs" routes to `/listen/text` (no regex match, falls through).
  - Orchestrator unit test for `/dispatch` round-tripping to the resolver via `execute_voice_play`.
  - Orchestrator unit test for `/listen/text` taking a transcript and producing the same tool call as `/listen` produces today.
  - Voice eval corpus: re-run existing audio fixtures through the text-only Gemma path; assert the same tool calls.
  - UTM e2e: extend `wakeword-fixture-e2e.sh` with a fast-path fixture.
- **Deployment:** Wakeword container redeployed to Pi via Podman/Quadlet (and to UTM for parity). Image grows ~100MB; Pi5 16GB has the headroom. Provisioning unchanged.
- **Dependencies:**
  - Add: `onnxruntime` (ARM64), Moonshine Tiny ONNX assets (~80MB, Apache 2.0 / MIT — verify before merge), silero-vad-onnx or webrtcvad.
  - Remove: none.
  - No new LAN dependencies. No new container.
- **Risk / spike before committing the full change:** Validate Moonshine Tiny accuracy on real ReSpeaker XVF3800 input (already ordered, see [hardware memory](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_hardware_respeaker_xvf3800.md)) with a 50-utterance corpus covering the ten BBC stations, the four verbs, and a handful of accents. If word-error rate on the closed-set grammar tokens exceeds ~5%, reconsider before building out the orchestrator endpoints.

## Latency budget (target)

```
fast path (regex hit):
  wake confirmed              0ms
  VAD trailing silence      ~300ms
  Moonshine inference       ~250ms
  regex + dispatch            ~5ms
  orchestrator → resolver    ~20ms
  resolver MediaSelector +  400-800ms (Tier 2, unchanged)
    mpv first audio
                            ─────
  total                     ~1.0-1.4s

slow path (regex miss → text Gemma):
  ... + text-only Gemma     ~800-1200ms (vs 2000-2200ms multimodal)
  total                     ~2.5-3.0s

fallback path (ASR fails → audio Gemma): unchanged from today.
```

Compare today's warm baseline of 2.0–2.5s for every utterance, and 7.5–10.3s on cold-start. The fast path covers the dominant utterance class; the cold-start cliff disappears for it entirely.
