# Wake-phrase strip misses "now this is" as a Jarvis mishearing

Status: shipped
Reported: 2026-05-22
Shipped: 2026-05-22 (same day, see commit)
Reporter: mazda (surfaced during /opsx:apply add-absolute-volume-set on UTM)

## Resolution

Patched the wake-strip regex in `crates/radiobox-orchestrator/src/wake_phrase.rs`
and `crates/radiobox-orchestrator/src/config.rs` (kept in sync). Third
alternation branch added: `^\s*-?\s*now\s+this\s+is[,.!?\s\-]+` — strips
ONLY the exact 3-word "now this is" phrase (case-insensitive via the
regex builder), defended against over-reach by negative regression tests
on "now playing" / "now then" / "now this works".

Tests added in `wake_phrase.rs::tests`:
- `strip_handles_now_this_is_jarvis_mishearing` (the reproducer)
- `strip_handles_now_this_is_with_comma_variant`
- `strip_handles_now_this_is_case_insensitive`
- `strip_does_not_eat_now_playing_or_now_then` (regression guard)

Verified on UTM 2026-05-22: TODO (user-owned).

## What happened

Wake-word fires, user says "Jarvis, set volume 7", Whisper-base.en
transcribes:

```
transcript=now this is set volume 7.
```

The wake-phrase strip (`crates/radiobox-orchestrator/src/wake_phrase.rs`)
has two branches:

1. `(\b(hey|hi|ok|okay|ay|may|my)\b[,.!?\s\-]+j\w+[,.!?\s\-]*)+` —
   prefix word + j-word.
2. `^\s*-?\s*j\w+[,.!?\s\-]+` — bare leading j-word.

"now this is" matches neither — no `j`-word anywhere. So the strip
returns `Missed`, the LLM aggregator sees the full transcript, and the
playback-control regex (which is anchored on the bare command) fails
to claim. Falls through to the LLM, which then misroutes or hallucinates.

This affects every skill, not just `volume_set` — but it was surfaced
specifically by `set volume 7` testing because that phrase is long
enough for Whisper to inject the "now this is" prefix; shorter
commands like "stop" / "pause" / "louder" don't seem to trigger it.

## Hypothesis

`now this is` is a 4-syllable Whisper mistranscription of `Jarvis,` (2
syllables). The "is" likely catches the trailing comma/silence.
Source=wakeword guarantees the wake-word fired, so a non-content
prefix is overwhelmingly the wake phrase, not user content.

## What to do

1. **Reproduce on UTM**: capture more examples by running `set volume N`
   commands and grepping the orchestrator log for transcripts that
   start with non-j-word filler. Build a small list — `now this is`,
   `not just`, `now jarvis`, etc.
2. **Decide whether to patch the wake-strip**: trade-off is false
   positives (stripping legit "now this is..." commands) vs false
   negatives (current state — these commands fall through to LLM).
   Since source=wakeword guarantees wake-word firing, false positives
   are rare; recommend patching.
3. **Patch**: extend the FILLER_LEAD_RE in `wake_phrase.rs` with a new
   alternation for observed mishearings. Possible pattern:
   `^\s*-?\s*(?:now\s+this\s+is|now\s+jarvis|no\s+jarvis)[,.!?\s\-]+`
4. **Test**: add unit tests for each observed mishearing in
   `wake_phrase.rs::tests`, plus a regression test that "now this is
   funny" (legit content) does NOT strip — actually it WOULD strip
   under the new pattern, but since source=wakeword that's acceptable.

## Don'ts

- Don't ship a wake-strip change as part of `add-absolute-volume-set`
  — it's broader than this change and deserves its own commit
  (see [[feedback_no_overengineering]] — scope creep is real).
- Don't pattern-match every conceivable Whisper mishearing
  defensively. Wait for actual transcripts from the kitchen rig before
  expanding the alternation.

## Related

- `crates/radiobox-orchestrator/src/wake_phrase.rs` — strip
  implementation + tests.
- OpenSpec change: `openspec/changes/add-absolute-volume-set/`
  (surfaced this during UTM verification; not blocking that change).
- [[project_lima_vs_utm_bbc_access.md]] — UTM is the source-of-truth
  for testing.
