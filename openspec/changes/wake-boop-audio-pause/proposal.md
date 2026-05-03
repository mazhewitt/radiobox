## Why

When the user says "Hey Jarvis" while audio is playing (live radio, podcast, or on-demand programme), the wake-word detection captures 4 seconds of audio that includes bleed from the speaker into the mic. This bleed mixes with the spoken command and degrades STT accuracy — the LLM hears a garbled overlay of Radio 4 plus the user's utterance. Instead of fighting bleed with AEC or prompt engineering, pause the audio before capture. A short earcon ("boop") after pause gives the user a clear "speak now" cue.

## What Changes

- **Resolver**: new `POST /unpause` endpoint that unpauses mpv via IPC (`set_property pause false`). Named `/unpause` to avoid colliding with the existing `playback_control/resume` MCP action, which re-resolves content via `resolve::play` and is a different code path.
- **Orchestrator**: new `POST /listening/start` route that calls resolver pause before capture; implicit unpause in `/listen` handler after the voice pipeline (and any TTS) completes — gated on the resolved command not being Stop/Pause/new-Play.
- **Satellite wakeword**: after wake detection, calls `/listening/start` synchronously (configurable timeout, default 500 ms), plays a `boop.wav` earcon to completion (`sd.wait()`), then captures the 4 s window and dispatches as before. In fixture mode, the `/listening/start` call is skipped so the satellite stays self-contained for unit tests.
- **Satellite packaging**: bundle a short (~250 ms) `boop.wav` earcon in the wakeword container image at a fixed path (`/opt/radiobox/assets/boop.wav`).
- **E2E fixtures**: updated wake-stop fixture test to assert the `/listening/start` call happens, the boop completes before capture, and `/unpause` is NOT called after a Stop command.

## Capabilities

### New Capabilities
- `audio-duck-on-wake`: Pause, earcon, capture, unpause cycle that eliminates speaker-to-mic bleed during wake-word utterance capture

### Modified Capabilities
- `wake-word-loop`: Wake detection now pauses audio (via the orchestrator) and plays an earcon before capturing the utterance window; capture starts strictly after the boop finishes playing, not immediately on detection
- `playback`: New `POST /unpause` endpoint on the resolver restores paused audio; orchestrator gains `POST /listening/start` endpoint for external pause orchestration
- `wakeword-packaging`: Satellite container image includes a `boop.wav` earcon asset at a known runtime path

## Impact

- **Resolver**: `playback.ts` (new `unpausePlayback()` returning `PlaybackState`, no-op when idle/playing), `playRoute.ts` (new `POST /unpause` handler returning the same envelope shape as `/pause`)
- **Orchestrator**: `resolve.rs` (new `unpause()` client mirroring `pause()`, including dry-run support), `http.rs` (new `POST /listening/start` route, implicit unpause at the tail of `post_listen` after the TTS step completes)
- **Satellite**: `wakeword.py` (new dispatch sequence: `/listening/start` → blocking earcon → capture → `dispatch_async` to `/listen`), `Containerfile` (earcon asset COPY), runtime path constant exposed for tests
- **Satellite CI**: unit tests for new dispatch order with mocked orchestrator; fixture-mode skip path; container-runtime test that the earcon WAV exists at the expected path inside the built image
- **Existing `/mcp/tools/playback_control`**: unchanged — `resume` action there continues to re-resolve content via `resolve::play`, which is a different path than the simple unpause needed here