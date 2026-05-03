## Context

Currently, when OpenWakeWord detects "Hey Jarvis", the satellite immediately begins a 4-second capture from the live ALSA stream. If audio is playing through the speaker, that audio bleeds into the mic and is captured alongside the user's spoken command. This mixed audio is sent to the orchestrator's `/listen` endpoint, where the STT+LLM pipeline must interpret a garbled overlay — degrading accuracy and causing misrecognition, especially for short commands like "stop."

The resolver already has `POST /pause` (sends `set_property pause true` via mpv IPC), and the orchestrator already calls it for the `playback_control/pause` MCP tool. There is no corresponding unpause endpoint, and the satellite has no mechanism to request a pause before capture.

The proposed solution adds three small pieces: a lightweight `POST /unpause` on the resolver, a `POST /listening/start` pause-before-capture endpoint on the orchestrator, and a reordered capture sequence in the satellite that pauses audio, plays a short earcon to completion, then captures the clean utterance.

## Goals / Non-Goals

**Goals:**
- Eliminate speaker-to-mic bleed during wake-word utterance capture by pausing audio before the capture window starts
- Provide a clear "speak now" cue (earcon) to the user so they know when to issue their command
- Ensure the boop itself is not captured by blocking on its playback (`sd.wait()`) before opening the capture window
- Restore audio after the voice pipeline (and any TTS readout) completes, unless the user explicitly stopped, paused, or replaced playback
- Keep the satellite's only dependency the orchestrator (no direct resolver calls from the satellite)
- No changes to the STT/LLM pipeline or prompt engineering

**Non-Goals:**
- Acoustic echo cancellation (AEC) or DSP-based bleed removal
- Changing the 4-second capture window duration
- Altering the `playback_control/resume` MCP tool (which re-resolves content via `resolve::play` — a different path)
- Streaming audio cancellation (this is a discrete pause/capture/unpause cycle)

## Decisions

### Decision 1: Pause (not mute, not duck)

**Chosen: `POST /pause` on the resolver (mpv `set_property pause true`)**

- Pause via mpv IPC is already implemented and returns in ~200ms
- For podcasts (Tier 1 RSS), pausing preserves exact playback position
- For live radio (Tier 2), losing ~4 seconds is acceptable
- Mute (volume → 0) keeps the stream consuming bandwidth and produces an awkward unmute-then-stop transition on "stop" commands
- Duck (volume → 20%) still bleeds into the mic, defeating the purpose

**Alternative considered**: Mute via `set_property volume 0`. Rejected because the stream continues behind the mute, and a "stop" command would produce an audible unmute before the stop takes effect.

### Decision 2: Orchestrator mediates the pause (satellite calls orchestrator, not resolver directly)

**Chosen: New `POST /listening/start` on the orchestrator**

- Satellite currently only knows the orchestrator URL (`RADIOBOX_ORCHESTRATOR_URL`)
- Orchestrator already owns the resolver client (`resolve::pause()` exists)
- Keeps a single dependency boundary: satellite → orchestrator → resolver
- No new environment variables or URL configuration needed on the satellite

**Alternative considered**: Satellite calls resolver `/pause` directly. Rejected because it would require the satellite to know the resolver URL, creating a new dependency and complicating the deployment topology.

### Decision 3: Implicit unpause in `/listen` handler (no `/listening/stop` endpoint)

**Chosen: Orchestrator's `post_listen` calls `resolve::unpause()` after the voice pipeline completes**

The orchestrator is the only component that knows the resolved-command type, and the unpause/no-unpause decision depends on that type. Putting the decision anywhere else (e.g. a satellite-driven `/listening/stop`) would require leaking the resolved command back to the satellite or sending the satellite a "did_unpause" hint — both add surface area for no benefit.

- The `post_listen` handler runs the full pipeline synchronously inside one HTTP request: STT → LLM → execute command → TTS (`speak_for_voice`) → return response
- Adding `resolve::unpause()` at the tail of `post_listen`, after `execute_voice_resolved_command` returns and after any TTS `speak()` call has completed, is straightforward and avoids needing a second endpoint
- Implicit means the satellite cannot forget to call it — there is no "fire-and-forget" path that leaves audio paused indefinitely

**Guard logic** (skip unpause when):
- Resolved command is `PlaybackAction::Stop` or `PlaybackAction::Pause` — the user explicitly killed or held playback
- Resolved command is `LiveStation`, `Podcast`, or `Programme` — a new mpv process is being started by the play path; the old paused mpv has been replaced
- Resolved command is `PlaybackAction::Resume` — the existing `playback_control/resume` re-resolves content, which is a play-path; treat the same as a new play

**Always unpause when**: `Search`, `NowPlaying`, `PlaybackAction::VolumeUp/VolumeDown/Next/Previous`, or any voice-pipeline error reached after the pause was issued.

**Alternative considered**: Separate `POST /listening/stop` called by satellite after dispatch. Rejected because the orchestrator owns the resolved-command knowledge; the satellite would have to be told what to do based on the response, which is strictly more complex than deciding inside the orchestrator.

### Decision 4: TTS readout completes before unpause

**Chosen: Unpause runs after `speak_for_voice()` returns inside `post_listen`**

The Piper TTS service plays the synthesised audio on the same speaker as radio playback. If we unpause radio while TTS is still being played, the two streams collide. Sequencing matters:

1. `execute_voice_resolved_command` runs (which itself may call `speak_for_voice` for `Play`/`Search`/`NowPlaying`/`Playback`)
2. The TTS call inside that function awaits the Piper `/speak` response — Piper is responsible for either blocking until playback finishes or scheduling the audio
3. Only after that returns does the orchestrator call `resolve::unpause()`

If Piper returns before audio playback completes (i.e. it queues the audio asynchronously), there is a residual collision risk. This is a known limitation of the current TTS contract; out of scope for this change but flagged for follow-up.

### Decision 5: Earcon played by satellite via `sounddevice`, blocking until complete

**Chosen: Short WAV (~250 ms) played via `sounddevice.play()` followed by `sd.wait()`**

- `sounddevice` is already imported and used by the satellite for ALSA capture
- A ~250 ms tone reads as a deliberate "ready" cue rather than a click; 150 ms was too short
- Bundled in the container image at `/opt/radiobox/assets/boop.wav` to avoid runtime asset fetching
- The earcon is played after the pause is acknowledged (or after the configured pause-request timeout if the request fails)
- **Critical**: the call sequence is `sd.play(...); sd.wait()` — without `sd.wait()` the boop overlaps the start of the capture window and is recorded as the first 250 ms of the dispatched WAV

### Decision 6: No-op pause when nothing is playing

**Chosen: Return `{paused: false}` from `/listening/start` when resolver state is idle**

The resolver's `pausePlayback()` already handles this gracefully (line 546-548 of `playback.ts`): if no mpv process is alive, it returns `{state: 'idle'}`. The orchestrator maps this to `{paused: false}` in the `/listening/start` response. The satellite still plays the boop and captures — the user experience is unchanged for "nothing playing" scenarios.

### Decision 7: Fixture mode skips `/listening/start`

**Chosen: When `RADIOBOX_WAKE_INPUT=fixture`, the satellite does NOT POST to `/listening/start`**

The fixture mode exists for self-contained satellite unit tests and for CI environments without an orchestrator. Requiring a reachable orchestrator for fixture mode would break those tests. The boop is still played (or fails silently if no audio device); the WAV is still dispatched to `/listen` if `RADIOBOX_ORCHESTRATOR_URL` is set.

The fixture-mode E2E tests under `deploy/` that DO have a running orchestrator are unaffected — they exercise the live `alsa` mode path or run against the deployed wakeword container.

### Decision 8: Unpause failure is logged and swallowed

**Chosen: A failed `resolve::unpause()` call inside `post_listen` does not change the `/listen` response**

If the resolver is unreachable or returns an error when the orchestrator tries to implicitly unpause, the right behaviour is to log a warning and return the normal `/listen` response. The alternatives are worse:

- Failing the `/listen` response would surface a confusing error to the satellite for a problem that is purely about background audio state
- Retrying inside `post_listen` would extend response latency unpredictably

The user-visible failure mode is "audio stays paused after a search/now-playing query" — they can recover with a subsequent voice command or by triggering a new play.

## Risks / Trade-offs

- **[Risk] Pause + boop adds ~400 ms latency before capture** (~200 ms pause ack + ~250 ms boop with `sd.wait()`) → Acceptable. The boop doubles as the "speak now" cue, so the latency is *signalled*, not hidden. Total user-perceived latency from wake to capture start is still under 600 ms.
- **[Risk] `/listening/start` timeout or failure** → Satellite plays boop anyway and captures. User experience degrades gracefully (possible bleed but functional). Logged as warning. Default timeout is 500 ms; configurable via env.
- **[Risk] Live radio (HLS) resume from a pause longer than ~10 s may fail or skip** → A wake → capture → pipeline → unpause cycle can wall-clock to 8–12 s (Gemma latency dominates). HLS playlists may have rotated by then; mpv will either error, restart from a fresh segment, or jump to live edge. This needs an explicit E2E test with live radio (not just podcast). If it regresses live-radio UX, the fallback is to fully `stop` instead of pause for live-radio content and re-resolve on unpause; deferred to follow-up if observed.
- **[Risk] TTS/unpause race** → If Piper returns from `/speak` before its audio has finished playing on the speaker, unpausing the radio causes a collision. Out of scope for this change; flagged for follow-up. See Decision 4.
- **[Risk] Resume after "what's playing" could produce a jarring audio return** → The audio returns exactly where it was paused. This is the expected behaviour — same as pausing and resuming any media player.
- **[Risk] Fixture mode skipping `/listening/start` diverges from production behaviour** → Acceptable: the divergence is a single conditional on `cfg.input_mode == "fixture"`, easy to inspect, and the alternative (requiring orchestrator for unit tests) is worse.