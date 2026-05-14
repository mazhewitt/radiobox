# Gemma routes "pause the timer" to `cancel_timer` instead of `pause_timer`

Status: needs-triage (pending S3.6 matrix verification)
Reported: 2026-05-13
Reporter: mazda (surfaced by claude during weather-skill §1.7 eval)

> **Note (2026-05-13):** S3.6 `scoped-dispatch-bbc-timer-shopping` is plausibly relevant — under scoped dispatch, "pause the timer" first hits TimerSkill's regex (which matches `^pause (?:the )?timer$` and yields `pause_timer`). The LLM only sees this utterance if the regex misses (e.g. "halt the timer"). The S3.6 matrix run will surface whether this misroute still appears under the new claim/picker shape. If yes, the scoped TimerSkill prompt may need stronger `pause_timer` vs `cancel_timer` few-shot anchors.

## What

During the live corpus eval against laptop Ollama + `gemma4:e4b`
(2026-05-13, `cargo test -p radiobox-voice --test eval_corpus
corpus_passes -- --ignored`),
[`sounds/pause-the-timer.wav`](../../sounds/pause-the-timer.wav)
produced this misroute:

- ground-truth transcript: `"pause the timer"`
- heard (ASR): `"pause the timer"` (no divergence)
- Gemma tool call: `cancel_timer()`
- expected: `pause_timer()`

ASR is correct here — Gemma chose the wrong tool. The voice system
prompt at
[`crates/radiobox-voice/src/lib.rs`](../../crates/radiobox-voice/src/lib.rs)
explicitly lists both:

```
- 'pause the timer' → pause_timer()
- 'cancel the timer' → cancel_timer()
- 'stop the timer' → cancel_timer()
- 'stop timer' → cancel_timer()
```

…so the rule is in the prompt; Gemma is still picking the wrong one.

## Pre-existing (not caused by weather pivot)

This isn't introduced by the weather-skill change on
[`claude/add-weather-skill-SshUo`](../../openspec/changes/2026-05-13-weather-skill/).
The same misroute would happen against the pre-pivot branch — the
prompt and tool schemas for timers are unchanged. The weather pivot
just surfaced it because the eval was rerun.

## Why this matters

- "Pause" and "cancel" are different operations: pause is recoverable
  (resume continues from where it stopped); cancel destroys the timer.
  Routing a pause to cancel is destructive to user intent.
- The household uses timers for cooking; a misrouted pause means the
  timer is gone and they have to set it up again.
- The error is silent — the orchestrator dispatches `cancel_timer`
  cleanly; the spoken confirmation may be vague enough that the user
  doesn't realise their pause was actually a cancel until the timer
  fails to chime.

## Possible directions

1. **Tighten the prompt.** Add an explicit disambiguation rule
   alongside the existing ones, perhaps emphasising that "pause" is
   *recoverable* and "cancel"/"stop" are *destructive*. Today's prompt
   is example-led; a rule statement may carry more weight in
   tool-selection.
2. **Add more `pause the timer` examples.** Currently only one
   example; padding with paraphrases ("hit pause on the timer", "halt
   the timer", "freeze the timer") may push Gemma toward the right
   variant. Risk: the prompt grows and accuracy on neighbouring tools
   regresses.
3. **Try a different model variant.** The eval already passes on the
   non-timer corpus. The other gemma variants (`gemma4:e4b-nvfp4`,
   `gemma4:e2b`) may have different tool-selection behaviour. A spike
   would tell us.
4. **Check whether this regression is sticky.** Run the eval 3-5 times
   and see whether `pause-the-timer` flips between `cancel_timer` and
   `pause_timer`. If it's intermittent, this is a robustness issue
   (temperature/sampling); if it's deterministic, it's a prompt issue.

## Acceptance (when promoted)

- `cargo test -p radiobox-voice --test eval_corpus corpus_passes
  -- --ignored` resolves `pause-the-timer.wav` to `pause_timer` with
  at least 4/5 trials.
- No regression on other timer entries.

## Related

- Voice-timers OpenSpec change (where the pause/cancel split was
  introduced): see `openspec/changes/archive/` for the timer slice
  history.
- Weather pivot that surfaced this:
  [openspec/changes/2026-05-13-weather-skill/](../../openspec/changes/2026-05-13-weather-skill/)
