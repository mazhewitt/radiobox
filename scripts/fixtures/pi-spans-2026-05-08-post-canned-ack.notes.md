# Pi span baseline — 2026-05-08, post `satellite-local-ack` deploy

5-turn (actually 17-wake) ear-test on Pi. Source: `pi-spans-2026-05-08-post-canned-ack.jsonl`
(extracted from `journalctl -u radiobox-wakeword -u radiobox-orchestrator -u radiobox-resolver`
between 22:25 and 22:30 BST, 2026-05-08).

Patches in flight:
- `satellite-local-ack`: orchestrator-side ack removed; satellite plays canned WAV post-VAD; no boop.
- VAD min-consecutive-speech gate (`RADIOBOX_WAKE_VAD_MIN_SPEECH_MS=200`, default) added a few minutes before the run.

Voice model: `gemma4:latest` (8B Q4_K_M) — note this is the heavier model; the previous baseline-play-stop.jsonl (2026-05-06) was on `gemma4:e4b`.

## Wake / capture (satellite)

| metric | value |
|---|---|
| wake events | 17 |
| no-speech bail-outs | 1 (turn `17d51832`, true silence) |
| VAD-endpointed captures | 16 / 16 (post-fix; no early endpoints on blip) |
| `wake.capture` dur | 950–3338 ms (median ~1.6 s) |
| `vad_speech_ms` | 384–1824 ms (the brief-blip pattern is gone) |

The blip pattern that was destroying turns earlier (vad_speech_ms 32–256 ms, dur ≤ 1 s) is **not present** in this run — the min-speech gate worked.

## End-to-end latency (warm)

For successful turns, the perceived gap from speech-end to first audio is roughly:

```
wake.capture (already past speech-end, this is just the tail)
voice.intent          ≈ 4.0–6.7 s   ← dominant lever; gemma4:latest (8B)
orch.tts.confirm      ≈ 1.0–2.5 s
orch.resolve          ≈ 0.5 s (stop) / ~2.2 s (live_radio T2) / programme via T1 RSS often skipped
```

Sample successful turns:

| turn | utterance kind | voice.intent | tts.confirm | resolve | total `orch.recv` |
|---|---|---|---|---|---|
| 03dce0d8 | stop | 4027 | 1088 | 504 | 5621 |
| 7cf198cc | stop | 5534 | 1135 | 501 | 7173 |
| 8fb18015 | stop | 5268 | 1048 | 502 | 6821 |
| 6734cde6 | live_radio | 4876 | 2519 | 2216 | 9613 |
| a1e69dbe | programme | 6689 | 2025 | (T1 RSS in orphan turn) | 23509 |
| 5da157e6 | programme | 5002 | 1933 | (T1 RSS) | 12583 |
| 9081836c | now_playing | 6280 | 5084 | n/a | 11585 |

## Cold start

| turn | voice.intent | note |
|---|---|---|
| 13dced0e | 18281 ms | Ollama unloaded between turns; `keep_alive: "24h"` is sent but model still cold. |

That 18 s outlier is consistent with the existing observation in `project_latency_observability.md` — `keep_alive` is not preventing every cold load; the model occasionally evicts.

## Accuracy / failure modes

| failure | turns | rate |
|---|---|---|
| gemma4 prose refusal ("I cannot help with that") | 30846ca0, 13dced0e | 2 / 16 ≈ 12.5 % |
| voice succeeded, downstream `orch.tts.error` (resolver miss) | 7eb8cea2 (programme intent → BBC content not found) | 1 / 16 ≈ 6 % |
| false wake on silence | 17d51832 | 1 / 17 ≈ 6 % (VAD bail-out caught it cleanly) |

Net **command-success rate ≈ 13 / 16 ≈ 81 %** for utterances that crossed the wake threshold.

## What this baseline tells us about the next levers

1. **`voice.intent` is the dominant gap (4–7 s warm).** The previous baseline on `gemma4:e4b` was ~2.0–2.2 s warm; `gemma4:latest` (8B) ~doubles it. Choosing model size is now an explicit cost/benefit knob — bigger model is more reliable but ~3 s slower per turn.
2. **`keep_alive: 24h` is not a guarantee.** The 18 s cold-start still happens. The orchestrator could send a periodic warm-up ping if the model is idle.
3. **Prose-refusal bug is still ~12 %.** Tracked in `project_voice_audio_refusal.md`. Mitigation today: a retry on the satellite side, or a closed-set fast path that bypasses the multimodal voice model for short utterances ("stop", "louder", live-station names).
4. **Gap A (speech-end → ack audible) is gone.** The canned ack played within ~200 ms in all turns the user reported; they confirmed by ear. No span captures it directly because `play_canned_ack` is fire-and-forget.
5. **Min-speech-ms gate is doing its job.** No more 32-ms blip endpoints.
