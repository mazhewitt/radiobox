## Why

Prod 2026-11-11 16:31:53 (`.scratch/bbc-resume-after-pause/04`): Whisper turned a ~1.3 s
near-silent capture into "the weeknd, placebo, blur, daily mix, the weeknd, ..."; the
classifier routed it to Spotify, which replaced a BBC programme.

## What Changes

- Pure `non_speech::looks_invented(text, audio_ms)`: repetition loop (>=3-token run occurring
  >=2 times, non-overlapping) or > 6.0 words/s of whole capture. The duration is measured
  from the received WAV (`non_speech::wav_duration_ms`), not `capture_ms` (the satellite's
  configured cap, always 4000 in prod); skipped when the body is not WAV or < 300 ms.
- A trip takes the existing `(beep)` short-circuit under marker
  `invented_transcript_discarded` (INFO log + `invented_reason` span attr), never re-prompts.
- Parked: higher confidence for content-replacing `llm_fallthrough` plays while another
  provider is playing.

## Impact

Orchestrator only (`non_speech.rs`, `http/listen`). No HTTP contract change.
