## Why

"Thank you, jarvis." on the wakeword source is a sign-off, but the wake-only-utterance
pass (`wake_phrase.rs`, ≤3 words ending in a j-word) strips it to empty BEFORE the
claim phase, so the 2026-09-20 courtesy pre-claim never sees it. The user gets the
late boop and a second listen window after saying thank you — exactly the annoyance
the courtesy change set out to remove. Origin:
`.scratch/courtesy-wake-only-strip/01-thank-you-jarvis-reprompts-instead-of-ending-silently.md`
(the deferred item in the archived `courtesy-phrase-turns` change).

## What Changes

- **Modify** the empty-post-strip decision in `/listen`: when `source=wakeword` and the
  strip yields an empty transcript, the RAW transcript is tested against the closed
  courtesy set first. On a match the turn ends as a silent terminal courtesy turn
  (`outcome=courtesy`, nothing spoken, no boop, no re-prompt, no window held);
  otherwise the existing boop/re-prompt short-circuit runs byte-identically.
- **Modify** the wake-phrase-strip requirement's trailing-j-word scenario, which named
  "thank you, jarvis." among the wake-only mis-transcriptions that take the re-prompt.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speech-understanding` — two requirements: "Wake-phrase strip before LLM invocation" (courtesy-precedence scenario; "thank you, jarvis." no longer listed as a wake-only rendering) and "Empty post-strip transcript triggers a late-boop" (courtesy carve-out).

## Known gap (deliberate)

The courtesy predicate strips only the literal address token `jarvis`, so a
courtesy sign-off whose NAME is mis-heard ("thank you, java.") still strips to
empty and re-prompts. Widening `strip_address_token` to the j-word wildcard
would change the shared predicate used by the follow-up pre-check and the
skill claim, so it is out of scope here; revisit if prod shows courtesy
sign-offs with a mis-heard name (`wake.stripped_empty` lines whose
`raw_transcript` starts with a courtesy phrase).

## Impact

`crates/radiobox-orchestrator/src/http/listen/mod.rs` only. No change to
`wake_phrase.rs` (the strip still reports `StrippedEmpty`), no contract change: the
satellite receives an ordinary OK `/listen` response with no speech and no
`expecting_reprompt` signal.
