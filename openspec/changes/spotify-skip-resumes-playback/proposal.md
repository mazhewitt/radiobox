## Why

A voice skip on Spotify ("skip song") left Spotify paused: the wake paused it for the mic, the Web API's `next`/`previous` does not resume a paused device, and the skip handler set the intent to `Playing`, so the end of the listen window owed no resume (`.scratch/spotify-skip/01`).

## What Changes

- After a successful voice Spotify `next`/`previous`, the orchestrator resumes Spotify (`PUT /v1/me/player/play`) the way a voice seek does, gated on the turn's epoch. A skip after "stop" also starts playback.
- BBC skip is unchanged (spoken refusal, normal end-of-listen resume).

## Capabilities

### Modified Capabilities
- `spotify-playback`: new requirement, a voice skip ends with Spotify playing.
- `audio-duck-on-wake`: the skill-dispatch transition list gains Spotify next/previous.

## Impact

`crates/radiobox-orchestrator/src/skills/playback_control/skip.rs`. No HTTP contract change.
