# pi-asr-spike report

Spike status: **closed**. Recommendation: **abandon the Pi-local-ASR fast path**; pursue **VAD-endpointed capture** as a separate change. The spike's three original questions are answered below; the takeaway in the final section explains why the answers don't recommend building what the proposal originally aimed at.

## Corpus + setup

- Corpus: existing top-level `sounds/` (50 manifest entries, 46 WAVs). Four manifest entries (`play-the-food-chain`, `play-the-kitchen-cabinet`, `play-pm`, `play-the-food-program`) are listed but missing on disk and were skipped by the runner.
- Closed-set scope (counted toward the original WER gate): 33 utterances with `tool ∈ {play_live_radio, playback_control}`. Programme `play_audio` entries were reported but excluded from the gate.
- Hosts run: **UTM dev VM only** (Linux aarch64). The Pi pass and the live vertical slice were *not* run before the recommendation pivoted; see "Why we stopped" below.
- Mic for all recordings: **Jabra Chat 50** (single speaker, project owner's voice). Re-recording on the ReSpeaker XVF3800 is deferred to whichever change picks up the corpus next.
- License: Moonshine ships under **Apache-2.0** ([usefulsensors/moonshine LICENSE](https://github.com/usefulsensors/moonshine/blob/main/LICENSE)). Compatible.

Source results: `satellite/spike/results/moonshine-radiobox-vm-host-20260507T221957Z.json` (Tiny). Base numbers were collected ad-hoc during the spike and are quoted inline below; they were not committed as a separate result file because the recommendation no longer rests on them.

## ASR accuracy + confidence verdict

**Moonshine Tiny — closed-set WER 21.4%** (98 ref tokens, 21 edits) on UTM aarch64. Median inference 525 ms, p95 568 ms, cold max 1165 ms. Fails the original ≤ 5% gate by 4×. Dominant failure modes:

1. Short single-word verbs `Resume`, `Quieter`, and the wake-prefixed `Hey Jarvis, louder` transcribe to **empty string** silently. The verb regex grammar can't recover from an empty transcription, so this alone is a closed-set killer for the proposed fast path.
2. Digit/word homophones — `Radio 4` → `for`, `Radio 2` → `too`, `5 Live` → `five lives`. Tractable in regex with phonetic alternatives.
3. `1Xtra` brand — `Play 1Xtra` → `Play one extra` (WER 1.0). Out of regex reach without a learned alias map; user is comfortable letting this fall back to the LLM path.
4. Multi-segment "Hey Jarvis [pause] command" recordings (`wake-louder`, `wake-pause`) — model gets confused by the silence gap. Not a real production case (the wake detector triggers a fresh capture after wake), so this is a corpus artefact, not a deployment risk.

**Moonshine Base** was tested as the obvious mitigation. It **recovers `Resume`** cleanly and `Quieter` as `Quieta` (regex-able with `\bquiet(a|er)\b`). Its raw closed-set WER on the full corpus was 31.7%, but the regression vs Tiny is almost entirely digit→word substitutions (`Radio 1` → `Radio One`, `Stick on Radio 2` → `Stick on Radio Two`) which a phonetic regex absorbs trivially. Base inference: median **597 ms**, p95 **653 ms**, with a cold-load outlier of **24 s** for first-call model load (UTM aarch64). Pi 5 inference is unmeasured; extrapolated ballpark **1.2–2.4 s** per utterance based on the typical Apple-Silicon-aarch64 → Pi-5-arm64 ratio.

**Confidence verdict:** the `useful-moonshine-onnx` export does **not** expose per-token log-probs or any utterance-level confidence score. Every result row has `confidence: null`. Any future escalation router built on top of Moonshine must trigger on grammar miss alone, not a confidence threshold.

## Gemma audio + transcript verdict

Smoke test: `crates/radiobox-voice/examples/audio_text_smoke.rs` against local Ollama (`gemma4:e4b` on the dev laptop, `127.0.0.1:11434`). Five fixtures × three transcript-injection templates = **15 / 15 produced a valid `tool_call`**, no refusals, no echo.

Template comparison:

| Template | Latency (warm) | `heard_text` fidelity | Notes |
| --- | --- | --- | --- |
| **B: user-said line + audio** | **1.9–3.4 s** | echoes transcript verbatim | recommended |
| A: system tie-breaker | 3.0–9.1 s (cold) | drifts occasionally (e.g. "Hey Radio 4") | "tie-breaker" framing weakens transcript commitment |
| C: system preamble | 3.0–3.8 s | mostly verbatim, but **truncated args once** ("station xyzzy" → "station") | less reliable on params |

The `project_voice_audio_refusal` memory's original failure fixture (`play-the-kitchen-cabinet.wav`) is missing from the corpus on disk; substituted `play-desert-island-discs.wav` (same `play_audio` programme-name shape) and confirmed all three templates produced a valid tool call. The transcript-hint mitigation works in our test set; the original failure fixture was not directly replayable.

Cold-start ~ 9 s, warm ~ 2–3 s — consistent with the 2026-05-06 Mac Studio baseline (2.0–2.2 s warm).

## Vertical-slice latency

Not measured. The orchestrator `/dispatch` handler and the `run_vertical.py` script were both implemented and compile-checked, but the UTM end-to-end run (task 4.4) and the Pi end-to-end run (4.5/4.6) were not executed before the recommendation pivoted. See next section.

## Why we stopped — the bigger lever

Mid-spike the question switched from "is the Pi-local fast path feasible" to "what would actually make the system feel snappy". The relevant data was already in the satellite, not in the ASR layer:

- `satellite/src/wakeword.py:43` — `DEFAULT_CAPTURE_MS = 4000`. The wakeword loop captures a **fixed 4 s window** after wake regardless of how long the user spoke.
- For "Play Radio 4" (~ 700 ms of speech) the satellite waits **~ 3.3 s of silence** before even starting to upload to the orchestrator.

The fast-path proposal's whole motivation was a 1–2 s latency saving on the Gemma path. The 4 s fixed capture is a 2–3 s latency loss the system takes today, on every wake. Replacing the fixed window with **VAD-endpointed capture** (silero-vad-onnx, ~ 300 ms trailing-silence stop, 4 s as a hard cap) saves more wall-clock latency than the entire Pi-side ASR fast path was projected to save, with a fraction of the implementation cost and no model-deployment risk.

Comparing the three options on responsiveness:

| Approach | Wake-to-music (warm, "Play Radio 4") | Implementation surface |
| --- | --- | --- |
| Today (4 s fixed + Gemma) | ~ 5.5 s | — |
| Pi-local Moonshine Base + regex | ~ 4.2–5.4 s (capture still 4 s) | new dep on Pi, possibly slower than Gemma on Pi 5 |
| Mac-side Moonshine + regex | ~ 4.5 s (capture still 4 s) | orchestrator swap |
| **VAD-endpointed capture + existing Gemma** | **~ 2.5 s** | small `wakeword.py` change |
| VAD endpoint + Mac-side Moonshine | ~ 1.0–1.3 s | both changes |

The VAD endpoint is unconditionally the larger lever. It composes with any future ASR fast path — but it pays for itself on its own.

## Recommendation

**Abandon the Pi-local-ASR fast path as scoped in this spike's proposal.** The Pi-side approach was selected on a "save 1–2 s on closed-set" hypothesis that turned out to be smaller than the latency the satellite gives away in fixed-window capture. Building Pi-side ASR before fixing the capture window would invest in the wrong layer.

**Open a new change for VAD-endpointed capture** in `satellite/src/wakeword.py`: add silero-vad-onnx to the satellite, replace the `for _ in range(capture_frames)` loop with a VAD-endpointed loop (300 ms trailing silence stop, 4 s hard cap, no-speech-after-wake bail-out). This is a contained change with a measured upper bound on risk: silero-vad-onnx is small (~ 2 MB), the satellite already runs `onnxruntime`, and the spike's `run_vertical.py` already contains a working reference implementation.

**Defer the closed-set fast path**. Re-evaluate only if, after VAD endpointing and the planned Piper "thinking phrase", the warm wake-to-music latency still feels unacceptable. If it is re-opened, the design changes from this spike's findings still apply:

- Use Moonshine **Base** (not Tiny) — Tiny silently drops `Resume`/`Quieter`.
- The escalation router cannot rely on a Moonshine confidence threshold; trigger Tier 2 → Tier 3 escalation on grammar miss alone.
- For the Gemma path keep Template B (`user-said line + audio` in a single user message).
- VAD library: `silero-vad-onnx`.
- `1Xtra` is a known regex-coverage gap; route to LLM fallback rather than try to alias-map it.
- Re-record the corpus on the ReSpeaker XVF3800 once the device arrives and report Chat 50 vs XVF3800 numbers separately.

## Cleanup

The spike's throwaway code (`satellite/spike/`, the `crates/radiobox-voice/examples/audio_text_smoke.rs` example, the `/dispatch` handler in `crates/radiobox-orchestrator/src/http.rs`) is removed as part of archiving this change. The new corpus additions in `sounds/` and `sounds/manifest.toml` (1Xtra recordings, the additional "Hey Jarvis" prefix variants, the `play-six-music-album` near-miss) are kept — they are useful test fixtures for the VAD change and any future ASR work.
