# Voice intent uses audio, not the ASR transcript, when regex misses

Status: closed (fixed in commit d53b6bf, validated on UTM 2026-05-12)

Closed by: skills-router branch commit `d53b6bf` ("Voice intent: send
both transcript and audio when available").

The fix went further than the original sketch (which proposed
swapping `FallThroughAudio` for `FallThroughText`). Instead, the
`Input` type is now a struct with both `text` and `audio` optional,
and `ollama.rs::chat` packs the OpenAI multimodal user-content array
with the text part first when both are present. Gemma sees the
Whisper transcript as the primary signal and can still consult the
WAV for disambiguation — so ASR mistranscriptions like "oat milk" →
"out of milk" and audio-mode refusals like "set timer 10 seconds"
both go away without losing the audio-as-backup signal.

UTM validation: user re-tested wake-word "set timer 10 seconds" and
it dispatched correctly through the LLM path with the transcript as
primary input.

Original status: needs-triage
Reported: 2026-05-11
Reporter: mazda
Reported: 2026-05-11
Reporter: mazda

## Symptom

On UTM, said: "add oat milk to the shopping list"

ASR server transcribed it correctly:

```
2026-05-11T21:14:20.263901Z  INFO radiobox_asr_server: transcribe rpc complete
  turn_id="e54feef7-b6cd-4e7b-9da0-ec021ace5383" dur_ms=86 transcript_len=34
  transcript=add oat milk to the shopping list.
```

WhatsApp shopping-list group received **"out of milk"**.

### Second example, same session (2026-05-11)

```
2026-05-11T21:20:48.900473Z  INFO radiobox_asr_server: transcribe rpc complete
  turn_id="5b8a1756-7725-4368-adab-c33772b9bc58" dur_ms=88 transcript_len=29
  transcript=add ice to the shopping list.
```

ASR transcript clean ("ice"); WhatsApp received **"ice tea"**. Same pattern as oat milk → out of milk: gemma's audio path substituted a more common phrase that the ASR transcript would have ruled out.

## Root cause

On a regex pre-parser miss (shopping-list is one of those — [intent_regex.rs:522-525](../../crates/radiobox-orchestrator/src/intent_regex.rs#L522-L525) explicitly falls through), [http.rs:545-548](../../crates/radiobox-orchestrator/src/http.rs#L545-L548) returns `AsrOutcome::FallThroughAudio(...)`, which builds `Input::Audio(bytes)` for the gemma call.

[ollama.rs:46-54](../../crates/radiobox-voice/src/ollama.rs#L46-L54) packages those bytes as `input_audio` and ships them to gemma4:e4b. The ASR transcript is recorded in the activation log for telemetry but **discarded** before the LLM call.

So gemma4:e4b heard the WAV directly and emitted `item="out of milk"`. The good whisper-base.en transcript ("oat milk") never reached the model.

## Why this matters beyond shopping list

Audio is the input for **every** gemma intent that misses the regex fast-path. Search queries, programme requests, anything not in the closed-set regex. We invested in the dedicated ASR server (project_followup_asr_pivot: base.en, 8.6% WER) specifically because gemma's audio understanding is weaker, but the orchestrator still feeds gemma raw WAV in the common path.

## Proposed fix (sketch — confirm before implementing)

In `try_asr_fast_path` ([http.rs:730+](../../crates/radiobox-orchestrator/src/http.rs#L730)), when ASR succeeded and regex missed, return `FallThroughText(asr_info.transcript)` instead of `FallThroughAudio(Some(asr_info))`. Keep `FallThroughAudio` only as the ASR-failure path (governed by `RADIOBOX_ASR_FALLBACK=gemma_audio`).

One-line behavioural change; the wiring already exists — `FallThroughText` is consumed at [http.rs:544](../../crates/radiobox-orchestrator/src/http.rs#L544).

Optionally add the shopping-list regex fast-path as belt-and-braces:
`^add (.+?) to (the )?shopping list\.?$` → captures `item` verbatim, skips gemma entirely.

## Notes

- The orchestrator container is the only thing that needs redeploying; ASR server is fine.
- Worth checking git log to confirm there isn't a load-bearing reason audio is still the default on regex-miss (might predate the ASR pivot landing in prod).
- Test surface: add a unit test in `try_asr_fast_path` (there are already tests at `http.rs:843+` driving `matched_resolved` / outcomes) for the regex-miss-with-good-transcript case.
