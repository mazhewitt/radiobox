# UTM Probe ZW6 fails when laptop ASR is down: gemma audio cold-start exceeds satellite /listen timeout

Status: resolved
Resolved: 2026-05-18 — supplanted by `openspec/changes/remove-voice-intent-audio-path/`. ASR is now mandatory; an unreachable ASR surfaces as a Piper error TTS + 5xx rather than gemma_audio fall-through (which was the underlying source of the ZW6 timeout). ZW6 now skips cleanly on hosts where the configured `RADIOBOX_ASR_URL` is unreachable.
Reported: 2026-05-14
Reporter: mazda (surfaced after the wake-fixture WAV fix unblocked the VAD layer)

## What

After [[wake-fixture-vad-bails-after-detect]] was fixed, ZW6 now
fails one layer further down. UTM journalctl shows:

```
[wakeword] wake.capture vad_endpointed=true vad_speech_ms=1056 ✓
[wakeword] POST http://127.0.0.1:8080/listen … Read timed out (30s)
[orchestrator] [listen] ASR fast-path failed
  error=ASR server unreachable at http://192.168.64.1:8645: transport error
[orchestrator] voice.intent dur_ms=28531 model=gemma4:e4b ok=true
```

So:

1. Wake fires, VAD endpoints cleanly → satellite posts ~68 kB WAV to
   `/listen`.
2. Orchestrator tries the ASR fast-path at the laptop gateway
   (`192.168.64.1:8645`) — unreachable, the macstudio_asr_server
   (whisper-MLX base.en) isn't running on the laptop.
3. Falls back to multimodal voice intent — gemma4:e4b audio mode,
   28.5 s cold-start.
4. Satellite's `requests.post(/listen, timeout=30)` times out at 30 s,
   races the orchestrator by ~1.5 s.

## Why this matters

The wake-loop's two slow-path scenarios (ASR down, gemma cold) now
combine into a deterministic ZW6 fail. `make test-utm` gate is red
even though the wake/VAD/dispatch pipeline works correctly — the
orchestrator just hasn't been given a fast text channel.

## Plausible mitigations

1. **Bring up macstudio_asr_server on the laptop before UTM smoke
   runs.** Memory `project_followup_asr_pivot` says base.en is the
   pick; memory `project_followup_ollama_macstudio_autostart` notes
   the Studio's Ollama doesn't auto-start. Same shape, but on the
   laptop: there's no daemon ensuring the ASR server is up when
   `make test-utm` runs. Easy fix: a `deploy/laptop` LaunchAgent or
   a make-target preflight that starts it.
2. **Pre-warm gemma audio mode on UTM-target Ollama.** Memory
   `project_ollama_openai_compat_keep_alive` shows the orchestrator
   pings `/api/generate` every 4 min to refresh the *text* keep_alive,
   but the audio path may not be warmed by an empty text prompt. A
   periodic 1-frame audio prime could keep the audio path warm.
3. **Bump satellite's `/listen` POST timeout.** It's hard-coded at
   30 s. Lifting to 60 s would tolerate the gemma cold-start in
   fixture/test scenarios. Cost: real production wake turns where
   the orchestrator is stuck would also hang for 60 s.

Option 1 is the cleanest — it brings UTM smoke closer to production
shape (where Pi has macstudio ASR as the fast path) rather than
papering over the slow fallback.

## Where it lives

- ASR fast-path call: orchestrator `/listen` handler (early branch).
- Satellite timeout: `satellite/src/wakeword.py` (search
  `request_timeout_s`).
- macstudio_asr_server: external project; see
  [[project_followup_asr_pivot]].

## Related

- [[wake-fixture-vad-bails-after-detect]] — VAD-layer fix that
  unblocked the prior ZW6 symptom and surfaced this one.
- [[project_followup_asr_pivot]] — base.en pick, latency budget.
- [[project_followup_ollama_macstudio_autostart]] — sibling auto-start
  issue (Ollama on Mac Studio).
