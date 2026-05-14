# Ask the user to repeat when scoped dispatch retry also fails

Status: blocked-on-dependency
Reported: 2026-05-14
Reporter: mazda (split out of `scoped-dispatch-prose-refusal-on-audio`)

## What

Today, when a picker-routed scoped dispatch errors:

1. We retry once with audio dropped (handled by
   `ollama::chat_with_text_fallback` — see the parent issue).
2. If the retry also fails, we return `SkillFailure` and the user
   hears nothing (wakeword `NoToolCall` suppression) or an error TTS.

The second-fallback proposal is: **speak a short "sorry, can you say
that again?" prompt and open a fresh listen window**, rather than
giving up silently. Same idea as Alexa/Google's re-prompt on parse
failure.

## Why this is gated on continued-conversation

We don't have a re-listen path yet — the satellite currently requires
the wake word as a hard boundary on every turn. "Say it again" without
a follow-up listen window degenerates to "say 'hey jarvis' again",
which is *worse* UX than the silent-failure status quo (the user
already said it twice — first attempt + the silent retry already used
the same recording).

The infra needed is exactly what
[.scratch/continued-conversation-no-rewake/](../continued-conversation-no-rewake/)
proposes. Once that lands, this becomes a small wrapper on the scoped
dispatch error path.

## Suggested shape (when unblocked)

- A new orchestrator helper, e.g. `dispatch_with_clarification(fut)`,
  that wraps the scoped LLM dispatch.
- On failure variants that are recoverable by user re-utterance
  (`NoToolCall`, `BadArgument`, `UnresolvedEntity`):
  1. Speak a short prompt (`"sorry, can you say that again?"` or
     more-specific where the failure kind allows — e.g.
     `"which station?"` for `UnresolvedEntity` with a known tool).
  2. Open the continued-conversation listen window.
  3. Re-enter the scoped dispatch with the new utterance.
- Cap at one clarification round to avoid pingpong loops.

## What we deliberately don't do

- Retry-with-audio-dropped is already in place (parent issue);
  clarification is the *next* fallback, not a replacement.
- The aggregator path is unchanged — clarification belongs on the
  scoped path where the picker has already established a topic.
- Don't pre-build the prompt copy here; the continued-conversation
  work will surface the right TTS surface and any chime conventions.

## Related

- [[scoped-dispatch-prose-refusal-on-audio]] — parent; the
  silent-retry-with-audio-dropped layer that landed today.
- [[continued-conversation-no-rewake]] — hard dependency.
- [[bbc-scoped-prefers-station-over-album-name]] — another scoped
  dispatch failure mode that a clarification ("which station?") would
  recover from cleanly.
