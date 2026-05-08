## Why

Wake-to-audio latency is currently dominated by `voice.intent` (Ollama/Gemma multimodal): 2.0–2.2s warm and 7.5–10.3s cold. Most utterances on this device are drawn from a small closed set — ten BBC live stations and four playback verbs ("stop", "pause", "louder", "softer") — that a regex would match in microseconds. Pulling forward [DESIGN.md:132](../../../design/DESIGN.md)'s documented STT-split fallback, plus a deterministic regex shortcut on top, would let most commands stay on the Pi and skip Ollama entirely.

Before committing to that work, three open questions need answers:

1. Is Moonshine Tiny accurate enough on the satellite's actual mic input (Jabra Chat 50 today, ReSpeaker XVF3800 once delivered) to drive a regex grammar?
2. Does the Moonshine ONNX export expose per-utterance confidence (log-probs or a usable proxy)? The answer determines the four-tier escalation shape later.
3. Does Gemma 4 E4B-it accept both audio and a transcript hint in the same turn without producing strange behaviour (echoing the transcript, refusing)? The transcript hint is the proposed mitigation for the [silent-refusal failure mode](../../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_voice_audio_refusal.md).

This change is a throwaway-grade spike whose single deliverable is a written spike report that answers those three questions and ends with one of: "build it as designed", "build it with these adjustments", or "abandon and do something else". Pi is not yet in production, so the spike may iterate freely on Pi without backwards-compat concerns once UTM has shown the approach works.

## What Changes

- **NEW:** `satellite/spike/` directory holding the standalone Moonshine runner and any throwaway helpers. Not wired into the running satellite service or the container image. Lives outside the `src/` boundary so it can't accidentally ship.
- **REUSED:** [sounds/](../../../sounds/) — the existing voice eval corpus (~45 WAVs at 16 kHz mono, with [sounds/manifest.toml](../../../sounds/manifest.toml) ground-truth) is the spike's input. It covers 9 of the 10 canonical stations, all four playback verbs, conversational wrappings, alias variants, and unresolvable negatives — enough to compute WER on the closed-set gate without recording fresh. Gaps are recorded in `satellite/spike/README.md` and called out in `report.md`: bbc_1xtra is unrepresented, "Hey Jarvis" prefix coverage is thin (two files), accents are single-speaker. Top-ups (if any) are captured through the Jabra Chat 50 today and re-run on ReSpeaker XVF3800 once it arrives.
- **NEW:** `satellite/spike/run_moonshine.py` — standalone script (no container, no service) that loads Moonshine Tiny ONNX, transcribes a directory of WAVs, prints per-utterance text + inference time + confidence (if exposed), and writes a JSON results file.
- **NEW:** `satellite/spike/run_vertical.py` — minimal end-to-end vertical: VAD endpoint a captured stream → Moonshine transcribe → simple regex match for one station and "stop" → POST a hard-coded `/dispatch`-shaped payload to the orchestrator. No manifest, no escalation, no spans, no health surface. Just enough to confirm the pipe is real.
- **NEW (orchestrator, throwaway):** A minimal `POST /dispatch { tool, params, transcript }` handler in [crates/radiobox-orchestrator/src/http.rs](../../../crates/radiobox-orchestrator/src/http.rs) for the spike to point at. Validates the tool name and routes through the existing `execute_voice_play` path. Not exposed via `/mcp/tools`. Removed in Slice 2 if findings invalidate the approach; otherwise hardened in Slice 2.
- **NEW (orchestrator, throwaway):** A small Gemma audio+transcript smoke test in `crates/radiobox-voice/examples/audio_text_smoke.rs` that posts a fixture WAV to Ollama with a transcript injected as a system message and asserts a valid tool call. Includes a re-run of the silent-refusal fixture from `project_voice_audio_refusal`.
- **NEW:** `openspec/changes/pi-asr-spike/report.md` (written at the end of the spike) with: WER on closed-set tokens, per-utterance latency, confidence verdict, the prompt template that worked for audio+transcript, observed gotchas, and a recommendation for Slice 2's shape.

**Non-goals (deferred to Slice 2):**

- VAD parameter tuning, model warm-up timing, container packaging, image-size budgets.
- The four-tier escalation router, `/listen/text`, the `/listen` transcript field, audio-only Tier 4 fallback.
- The grammar manifest from `radiobox-common`, CI drift checks, the verb table.
- New span types, `rank_path` enum extension, observability dashboard updates.
- DESIGN.md changes — done in Slice 2 once the new shape is operational.

## Capabilities

No spec changes in this slice. The spike does not modify any capability; its output is a spike report that informs Slice 2's spec edits.

## Impact

- **Code:** Throwaway scripts under `satellite/spike/` and `crates/radiobox-voice/examples/`. One minimal `/dispatch` handler in the orchestrator, kept narrow so it can be deleted if findings invalidate the approach.
- **APIs / external surface:** A throwaway `POST /dispatch` on the orchestrator. Not exposed via MCP. May be removed in Slice 2.
- **Tests / fixtures:** 50-utterance WAV corpus committed under `satellite/spike/corpus/`. No CI tests added — this is an exploratory slice, not a test surface.
- **Deployment:** None. The spike runs from a developer checkout on UTM and Pi; nothing ships in container images.
- **Dependencies:**
  - Add (spike scope only, not wired into the satellite container): Moonshine Tiny ONNX assets, `onnxruntime` (already present in `satellite/uv.lock`), a VAD library (silero-vad-onnx or webrtcvad — picked during the spike).
  - Remove: none.
- **Risk:**
  - Spike shows WER > 5% on closed-set tokens → the whole approach is reconsidered in the spike report; Slice 2 either falls back to the documented `whisper-rs` STT split, picks a different small ASR model, or is abandoned.
  - Spike shows Gemma misbehaves with audio+transcript → the four-tier design's Tier 3 collapses into Tier 2/Tier 4 and we lose the silent-refusal mitigation. Slice 2 adapts.
  - Spike runs only on Chat 50 (XVF3800 not delivered) → Slice 2 starts on Chat 50 numbers; the corpus is re-run on XVF3800 when it arrives and the spike report is amended.

## Exit criterion

The spike is done when `report.md` is committed and either:

1. **Build it.** WER ≤ 5% on closed-set grammar tokens AND a fixture WAV ends up playing the right station via the regex fast path on Pi. Slice 2 proceeds with the design as proposed (with whatever adjustments findings recommend).
2. **Adjust and build.** Numbers are close but not clean — spike report lays out the specific adjustments for Slice 2.
3. **Abandon.** Numbers don't support the design. Findings doc explains why and recommends an alternative (likely the documented `whisper-rs` STT split or sticking with audio-only and accepting the 2s warm gap).
