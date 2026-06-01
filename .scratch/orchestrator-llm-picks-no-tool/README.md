# Orchestrator HTTP 500 — "model did not pick any tool — replied with prose"

Status: needs-info
Reported: 2026-05-31
Reporter: mazda

## Problem

During a long wakeword-tuning session on 2026-05-31, two wake events
arrived at the orchestrator's `/listen` endpoint and came back with errors
that look LLM-side, not wake-side:

**Case A (HTTP 500, 21:33:14):**
```
dispatch to http://127.0.0.1:8080/listen returned HTTP 500:
{"ok":false,"tool":null,"result":null,
 "error":{"kind":"internal",
          "message":"model did not pick any tool — it replied with prose: \"\" (heard nothing structured)"}}
```

The user's wake confidence was 0.944, dispatched payload was 4 s of audio.
The LLM replied with empty prose (`""`) — likely the ASR transcript was
empty or near-empty and gemma4 had nothing to act on, but instead of an
empty-transcript guard the path bubbles up as a 500.

**Case B (HTTP 400, 21:36:30):**
```
HTTP 400: {"ok":false,"tool":"play_spotify",
 "result":{"tts":{"attempted":true,"audio_out":"alsa","chars":39,
                  "duration_ms":4241,"success":true,
                  "voice":"en_GB-northern_english_male-medium"}},
 "error":{"kind":"validation",...
```

LLM picked `play_spotify` and TTS spoke a response (so user heard something),
but a validation error fired downstream (truncated in the log line — need
more context).

## Why it matters

Both failures look like wake worked perfectly (high confidence detections),
but the user experiences "nothing happened" / "wrong thing happened". That's
indistinguishable from "wakeword broken" from the user's perspective and
muddies any wake-side debugging. During the high-volume-AEC investigation
these were initially conflated with wake failures and drove a lot of wrong
hypotheses.

## What we know

- Both seen on `radiobox-orchestrator.service` running model
  `gemma4:e4b-nvfp4` (per `voice.intent` span attrs)
- HTTP 500 has empty transcript implied ("heard nothing structured" +
  empty prose string)
- HTTP 400 returned tool name `play_spotify` but failed validation;
  TTS still played
- Frequency unknown — 2 events out of ~20 wake dispatches in a session

## What we don't know

- What ASR transcripts triggered each — would tell us if the problem is
  empty-transcript handling (500) or specific Spotify request shapes (400)
- Whether these are reproducible or transient
- Full HTTP 400 error body (truncated in the journalctl line)
- Whether 500 should ideally be a graceful "didn't catch that" + ack TTS
  instead of bubbling as an error

## Next steps when picked up

1. Search orchestrator logs for `model did not pick any tool` and `kind":"validation"` over the last week to gauge frequency
2. Pull the full 400 error body for the case-B turn (turn_id is in the
   nearby span; cross-reference orchestrator logs)
3. Check `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs`
   (or wherever the "model did not pick any tool" string lives) and decide:
   should empty-transcript turns be classified as user error (silent ack)
   rather than orchestrator internal error (HTTP 500)?
4. For HTTP 400 on play_spotify: examine the validation error structure
   and decide whether the LLM's tool args need stricter schema enforcement
   in the prompt vs. graceful fallback on validation failure

## Why I'm flagging this now

- Discovered while investigating the wakeword-during-music issue
  (resolved separately via PP_ECHOONOFF=0 — see
  [wakeword-high-volume-aec](../wakeword-high-volume-aec/))
- Not blocking, but creates ongoing user-facing confusion
- Worth catching before it gets blamed on wake/AEC again
