## Why

Everyday skip phrasings ("skip this song", "next track", "skip it", "last song", "go back a track") miss the anchored `^(?:next|skip)$` / `^(?:previous|previous track|go back)$` playback-control regexes and fall through to the LLM aggregator, which is slow and sometimes misroutes them (.scratch/spotify-skip/02). The phrase set is closed, so a regex is the right tool.

## What Changes

- Widen the `PlaybackControlSkill` `Next` and `Previous` regexes to the closed set of song/track/tune phrasings plus `skip it|this|some` and an optional trailing `please`.
- `one` and `episode` stay out: "next one" / "previous episode" remain BBC episode stepping.
- BBC keeps the "there's nothing to skip on the radio" refusal for the new phrasings.
- Not in scope: "get track" claims, skip counts ("skip 7 songs"), "play a new song".

## Capabilities

### Modified Capabilities
- `skill-routing`: the PlaybackControlSkill regex table gains the new Next/Previous phrasings; four new scenarios.

## Impact

`crates/radiobox-orchestrator/src/skills/playback_control/mod.rs` (two regex strings); router tests. No resolver contract change.
