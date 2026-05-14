# Scoped-skill dispatch surfaces gemma's multimodal prose-refusal as `Internal` SkillFailure

Status: resolved
Reported: 2026-05-14
Resolved: 2026-05-14
Reporter: mazda (surfaced by claude during S3.6 UTM smoke 7.x)

## What

UTM live wakeword run, 2026-05-13 19:29 BST:
- User said: "set a 12 second timer"
- ASR (whisper.cpp ggml-base.en) mistranscribed as: `java is set at 12 second timer.`
- Picker correctly chose `timer` (picker_pick=timer, route_path=picker_routed) ✓
- TimerSkill scoped dispatch failed: `outcome:"internal", ok:false, dur_ms:2845`
- Error TTS attempted ("sorry, something went wrong" or similar)
- User heard weather TTS from a DIFFERENT (overlapping) turn ~5s later, concluded the timer triggered weather

The failed turn's activation has been evicted from the FIFO buffer (cap=100), so the exact `SkillFailure` message is not recoverable. The most plausible root cause matches `project_voice_audio_refusal` memory: gemma4:e4b returned a prose refusal instead of a tool_call when given the audio segment.

## Why I think it's the multimodal-refusal pattern

Repro attempt via `curl /say -d '{"text":"java is set at 12 second timer."}'` (text-only) **succeeded cleanly** — `tool=start_timer, duration_secs=12`. The wakeword `/listen` path sends `Input { text, audio }` to the scoped LLM; `/say` sends `Input { text, audio:None }`. The only difference is audio presence. Pre-existing memory `project_voice_audio_refusal` documents the same pattern in the aggregator path.

So the SkillFailure path is:
1. `ollama::chat(scoped_prompt, [timer_tools()], text+audio)` returns a chat response with prose ("I cannot help with that.") and no tool_calls.
2. `tools::tool_call_to_command` fails with something like "no tool_call in chat response".
3. TimerSkill::dispatch returns `SkillFailure::new(SkillFailureKind::Internal, ...)`.

## Why this isn't a S3.6 regression

The aggregator path has had this failure mode since S2 — `project_voice_audio_refusal` was filed before any of S3.5/S3.6 landed. S3.6 just exposes the same gemma multimodal-refusal behaviour on the scoped path. Routing did its job (picker picked timer correctly). The fragility is downstream in the LLM call.

## Plausible mitigations

1. **Drop audio when text is confident.** If ASR returned a non-empty transcript with reasonable confidence, the scoped dispatch could send `Input { text, audio: None }` — gemma's text-only path was robust on the same transcript. Cost: lose the disambiguation channel for the rare case where text is wrong and audio would correct it.
2. **Treat the no-tool-call case as a retry.** If `tool_call_to_command` fails with "no tool_call", retry once with audio dropped. Cheap fallback for a known transient failure mode.
3. **Suppress error TTS for `Internal` SkillFailures on the listen path** so the user doesn't hear an error TTS that collides with a later turn's TTS (the UX symptom of the collision was the cleanest evidence here).

Option 2 is the least invasive — keeps the multimodal-first behaviour but recovers when gemma refuses. Worth a try first.

## Where it lives

- `crates/radiobox-orchestrator/src/skills/timer.rs` / `weather.rs` / `bbc.rs` / `shopping_list.rs` — all four scoped dispatches send `Input { text, audio }`.
- `crates/radiobox-voice/src/ollama.rs` — `chat` returns the tool_call; the audio path is built upstream.
- `crates/radiobox-voice/src/tools.rs` — `tool_call_to_command` returns the parse error.
- `project_voice_audio_refusal` memory — historical context on the aggregator-side equivalent.

## Resolution (2026-05-14)

Picked option 2 (silent retry with audio dropped on `NoToolCall`).

Added `ollama::chat_with_text_fallback` in
[crates/radiobox-voice/src/ollama.rs](../../crates/radiobox-voice/src/ollama.rs):
it calls `chat`, and if the result is `Err(VoiceError::NoToolCall { .. })`
*and* the input had both text and audio, retries once with `audio: None`.
Other error variants (`OllamaUnreachable`, `BadArgument`, `UnknownTool`)
pass through unchanged.

All four picker-routed scoped dispatches now go via the helper:

- [timer.rs](../../crates/radiobox-orchestrator/src/skills/timer.rs) — `TimerSkill::dispatch`
- [weather.rs](../../crates/radiobox-orchestrator/src/skills/weather.rs) — `WeatherSkill::dispatch`
- [bbc.rs](../../crates/radiobox-orchestrator/src/skills/bbc.rs) — `BbcSkill::dispatch` (scoped LLM path)
- [shopping_list.rs](../../crates/radiobox-orchestrator/src/skills/shopping_list.rs) — `ShoppingListSkill::dispatch`

The aggregator (`llm_fallthrough.rs`) is intentionally **not** changed —
text-only fallback there would defeat the audio-as-disambiguation channel
on the open-vocab path, where the picker hasn't already established a
text-confidence baseline.

Coverage:

- `chat_with_text_fallback_retries_text_only_on_no_tool_call` — verifies
  the second call switches to text-only string content and the
  `start_timer` tool call comes through on retry.
- `chat_with_text_fallback_no_retry_when_no_audio` — verifies a single
  call when audio was never present.

### Follow-up

The companion proposal — "ask the user to repeat when the retry also
fails" — is filed as
[[scoped-dispatch-ask-again-on-failure]] and gated on
[[continued-conversation-no-rewake]] (we can't ask the user to repeat
without a re-listen window).

## Related

- `.scratch/asr-misroutes-quieter-as-weather/` — different root cause (ASR mishears verb as noun) but similar UX shape (timer-shaped utterance routes elsewhere).
- `.scratch/bbc-scoped-prefers-station-over-album-name/` — S3.6's BBC scoped regression. Different failure mode (LLM picks wrong tool from list), but tagged together as "scoped LLM dispatch fragility" follow-ups.
- `.scratch/scoped-dispatch-ask-again-on-failure/` — the "ask user to repeat" follow-up; depends on continued-conversation.
- `.scratch/continued-conversation-no-rewake/` — re-listen window required by the ask-again follow-up.
