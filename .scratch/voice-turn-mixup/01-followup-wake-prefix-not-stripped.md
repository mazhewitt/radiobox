# Bug: follow-up transcripts keep the wake-phrase prefix, mis-biasing the picker

Status: ready-for-agent
Priority: high
Reported: 2026-07-08
Reporter: mazda (prod incident, turn `2aae3544-6089-4327-bd6f-1ef1101ba352`)

## Symptom

During the follow-up window after "play radio 4", the user said
"hey jarvis, set volume 7". ASR transcribed it perfectly, but the classifier
picked `llm_fallthrough` (confidence 0.70) instead of the volume skill
(`skills/playback_control/volume.rs`). The turn then died in the slow
aggregator path (see issue 03) and the volume never changed.

## Evidence (Loki, 2026-07-08 05:12:50 UTC)

```
[listen] post-ASR transcript ready source=follow_up
  raw_transcript=hey jarvis, set volume 7.
  stripped_transcript=hey jarvis, set volume 7.  stripped=false
[router] hybrid: classifier confident, using its pick
  picker_pick=llm_fallthrough confidence=0.7026 mechanism="classifier"
```

Contrast with the wakeword-sourced turn seconds earlier, where the same kind
of transcript was stripped and routed at 0.99 confidence.

## Root cause

`crates/radiobox-orchestrator/src/http/listen.rs:279` gates wake-phrase
stripping on `source == "wakeword"`:

```rust
let stripped = if source == "wakeword" {
    match crate::wake_phrase::strip(...)
```

Follow-up captures (`source == "follow_up"`) bypass `wake_phrase::strip`
entirely. But users naturally re-say "hey jarvis" inside the follow-up
window (especially when the box has been slow), so follow-up transcripts can
carry the wake prefix — and the retained prefix skews the classifier away
from the concrete skill toward `llm_fallthrough`.

## Recommended fix

Strip the wake phrase for `follow_up` source too. Unlike the wakeword path,
a strip *miss* is expected and fine (most follow-ups won't contain the
phrase) — reuse the existing `StripOutcome` miss handling, i.e. fall through
unstripped without the `wake.strip_miss` warning. The `stripped_empty` →
late-boop short-circuit path needs a decision: a follow-up consisting of
*only* "hey jarvis" probably means "I'm about to speak" and re-arming or
boop is reasonable, but at minimum it must not be routed as a command.

## Test surface (TDD)

- Failing test first, in `tests/http_listen.rs`: POST `/listen` with
  `source=follow_up` and a transcript beginning "hey jarvis, set volume 7"
  → assert the routed transcript is "set volume 7" (and, with the stub
  picker corpus, that it routes to `playback_control`, not
  `llm_fallthrough`).
- Keep green: follow-up without a wake prefix routes unchanged (no strip,
  no warning).
- Edge: follow-up that is wake-phrase-only → not routed as a command.
- `make test-local`, then `make test-all` per CLAUDE.md.

## Notes

- Consider adding "hey jarvis, set volume N" (follow-up form) to the picker
  classifier corpus (`.scratch/picker-classifier-corpus-growth/` is the
  ongoing effort) so the classifier is also robust when a prefix survives.
