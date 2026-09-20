# Satellite capture window closes at the pause after the wake phrase — real commands arrive truncated

Status: ready-for-human — design call needed before any code: (a) a longer post-wake no-speech grace for window 1 only vs (b) semantic endpointing (needs streaming ASR, not available), vs (c) accept and route to a re-prompt. Recommend (a) as a measured sweep: replay the NAS wake-clip corpus with `RADIOBOX_VAD_NO_SPEECH_MS` (window 1) at 500 / 800 / 1200 and count vad-bail vs added latency on true commands, then pick. Loop-able once the value is chosen.
Reported: 2026-09-20
Reporter: Maz + Claude (hoisted from `.scratch/m5-ultra-studio-upgrade/01`, "Not fixed by hardware")

## Symptom

The nightly turn audit (2026-08-10 → 2026-09-12, 698 turns) classified **33 turns
as `failure:vad-bail`**: both capture windows bailed on no-speech, yet the
large-v3 ground truth on the clip shows real speech. Example from the audit:
"put oatmeal on the shopping list" reached prod ASR as "jarvis" — the user
paused after the wake phrase, `vad_no_speech_ms` (500 ms, `satellite/src/config.py`
`DEFAULT_VAD_NO_SPEECH_MS`) expired, and the window closed before the command.

## What exists already

- `voice-reliability/02-vad-short-command-endpointing` (shipped) tuned the
  *start* of speech (`DEFAULT_VAD_MIN_SPEECH_MS`, the preroll-boundary relaxed
  gate) so short imperatives are not cut short. It did not touch the
  *no-speech bail* that fires when the user has not started yet.
- Window 2 (the late-boop retry) exists but bails the same way.
- The 2 s preroll clip corpus on the NAS (`wake-clips/`, replayable at 100 %
  since `RADIOBOX_WAKE_CLIP_PREROLL_MS=2000`) is the offline surface for a sweep.

## Why hardware does not fix it

The gap is on the Pi, between wake and first speech frame; ASR speed on the
Studio is irrelevant. The M5 note flagged it as worth doing regardless.

## Open questions for the human

1. Is a longer window-1 grace acceptable latency-wise? Every *false* wake
   (~3.7/day after VAD 0.5) then also holds the mic longer before bailing.
2. Should the grace apply to window 1 only (window 2 already follows a boop
   the user heard)?
3. What is the target: halve vad-bail (33 → ~16/month) at ≤ +300 ms p50 on
   true commands?

## Comments
