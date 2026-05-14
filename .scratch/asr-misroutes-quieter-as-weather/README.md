# ASR mistranscribes "Quieter" as "what's the weather"; Gemma routes to weather_query

Status: needs-triage (pending S3.6 matrix verification)
Reported: 2026-05-13
Reporter: mazda (surfaced by claude during weather-skill §1.7 eval)

> **Note (2026-05-13):** S3.6 `scoped-dispatch-bbc-timer-shopping` doesn't directly target this — the root cause is ASR mishearing "quieter" as "what's the weather", which any LLM router will then plausibly classify as weather. The S3.6 matrix run will surface whether this still fires under the new picker; if yes, fix lives upstream in ASR, not in routing.

## What

During the live corpus eval against laptop Ollama + `gemma4:e4b`
(2026-05-13, `cargo test -p radiobox-voice --test eval_corpus
corpus_passes -- --ignored`), [`sounds/quieter.wav`](../../sounds/quieter.wav)
produced this misroute:

- ground-truth transcript: `"Quieter"`
- heard (ASR): `"what's the weather"`
- Gemma tool call: `weather_query(horizon="today")`
- expected: `playback_control(action="volume_down")`

The transcript divergence is real — the eval report's "Transcript
divergences" section confirms ASR transformed the utterance:

```
sounds/quieter.wav — ground truth "Quieter" vs heard "what's the weather"
```

Given what Gemma was told, it routed correctly. The bug is upstream
of the LLM.

## Why this matters

- The weather skill (shipped on `claude/add-weather-skill-SshUo`) made
  `weather_query` reachable as a Gemma tool. Before that, the same
  ASR mistranscription would have triggered a refusal or fall-through.
  Now it produces a *plausible-sounding wrong action* — the user
  asked to turn the volume down and instead hears today's forecast.
  That's a worse failure mode than the old "I couldn't understand".
- Other "Quieter"-class misroutes are likely (single-word, low-SNR
  utterances mistranscribed into popular phrasings).

## Why this is not blocking the weather PR

The pivot to Gemma-routed weather (see
[openspec/changes/2026-05-13-weather-skill/](../../openspec/changes/2026-05-13-weather-skill/))
is *correct* given correct ASR input. This ticket is about ASR
robustness for short, single-word commands, not about tool selection.

## Possible directions

1. **Improve ASR for short utterances.** Whisper-MLX `base.en`
   (current ASR pick per
   [`project_followup_asr_pivot`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_asr_pivot.md))
   is the bar today. A small-model spike against the playback-control
   corpus may surface a better short-utterance option. Past ASR pivot
   measured at 8.63% WER overall, but single-word commands are likely
   well above that average.
2. **System-prompt guardrail.** Add a rule to the voice prompt that
   `weather_query` requires explicit weather/temperature/forecast/rain
   keywords; refuse if the heard text doesn't contain one. This would
   force a refusal on "what's the weather" if ASR ever produces it
   from a non-weather utterance — but it's a band-aid because it
   penalises legitimate weather questions phrased without those
   keywords (none documented today, but a future "how cold is it"
   risks the same trap).
3. **Confidence threshold on ASR output.** If ASR returned a
   confidence score for the whole utterance, the orchestrator could
   refuse to act on low-confidence transcriptions. Out of scope for
   the current ASR client.
4. **Live A/B against the actual `quieter.wav`.** May reveal whether
   this is a one-off acoustic artefact or a systematic short-utterance
   failure. The WAV is in the repo; a 5-minute spike against
   `whisper-cli` directly would tell us a lot.

## Acceptance (when promoted)

A weather-skill change is needed only if the failure persists after
addressing ASR. Until then, this is an ASR-robustness ticket. Promote
to OpenSpec once we have measurements showing whether the issue is
limited to `quieter.wav` or generalises.

## Related

- Weather pivot:
  [openspec/changes/2026-05-13-weather-skill/](../../openspec/changes/2026-05-13-weather-skill/)
- ASR pick rationale:
  [`project_followup_asr_pivot`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_followup_asr_pivot.md)
