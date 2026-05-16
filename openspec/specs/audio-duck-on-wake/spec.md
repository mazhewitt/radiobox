# audio-duck-on-wake Specification

## Purpose
Defines the audio ducking behavior when wake-word detection triggers, including pausing playback before capture and automatically unpausing after voice processing completes.
## Requirements
### Requirement: Wake-word detection triggers audio pause before utterance capture

When the wake-word service detects a wake word above the configured confidence threshold, the service SHALL always POST `/listening/start` to the orchestrator (in `alsa` mode only), regardless of the resolver state. The orchestrator SHALL apply the duck mediation appropriate to the current playback state:

- **A timer chime is currently firing**: attenuate the chime sink by approximately 20 dB for the duration of the wake-driven listening window, and return `{paused: false, chime_ducked: true}` to the satellite. The chime SHALL continue playing at the attenuated level so the user can still hear it; the attenuation makes the user's barge-in command audible to the mic. The orchestrator SHALL restore the chime's original level after `/listen` resolves, in the same way music playback is unpaused, UNLESS the resolved command silenced the chime via the chime context override. **Backend caveat**: on hardware where the chime backend is `aplay` (no live volume control — aplay can't seek or scale a playing stream), the "attenuate" SHALL degrade to a graceful silence-during-listen: the satellite SHALL stop the in-flight chime when ducking is requested, and SHALL NOT restart it on restore (aplay can only restart from the beginning, which is worse UX than letting the chime end early). On hardware where the backend is `sounddevice` (PortAudio with a writable PCM buffer — e.g. the Pi's `plug_C50_chime`), full live attenuation works and the chime continues playing at the reduced level. Both branches return `chime_ducked:true` and execute the restore-or-silence-aware unpause path; the difference is purely the audible chime envelope during the listen window.
- **`current_provider == Spotify`**: pause the Spotify Connect stream via `PUT /v1/me/player/pause` on the named librespot device. The orchestrator SHALL NOT issue `resolve::pause` on this branch — the resolver / mpv only owns BBC content, so calling it would be a wasted round trip while the Spotify stream kept playing over the user's voice. The response SHALL be `{paused: <bool>, source: "spotify"}`, where `paused` is `true` when the Spotify API accepted the pause and `false` when the pause attempt failed (degraded client, no active device, network error). A failed Spotify pause SHALL NOT fail `/listening/start` — the listen window still opens; the satellite captures the user's command as best it can over the residual audio.
- **`current_provider == Bbc` and resolver playing media** (live radio, podcast, programme): pause mpv via IPC and return `{paused: true}` to the satellite. The pause SHALL preserve playback position (for podcasts) or accept HLS edge-skip on resume (for live radio).
- **`current_provider == Bbc` and resolver idle or stopped**: return `{paused: false}` — pause is a no-op.

When `current_provider == Spotify` and a chime is also firing, the chime-ducking branch takes precedence (chimes are short and typically need acknowledgement); the Spotify pause SHALL NOT fire on that branch. The unpause path that runs after `/listen` resolves correctly resumes Spotify via the same provider check (see "Audio automatically unpauses…" below).

The single-dependency invariant on the satellite (only depends on orchestrator) is preserved.

#### Scenario: Wake detection pauses active playback before capture

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** audio is currently playing (resolver state is `playing`)
- **THEN** the satellite POSTs to the orchestrator's `/listening/start` endpoint with a default 500 ms timeout
- **AND** the orchestrator forwards a pause request to the resolver
- **AND** the resolver pauses mpv playback via IPC
- **AND** the orchestrator returns `{paused: true}` to the satellite
- **AND** the satellite opens the VAD-endpointed capture immediately after receiving the response

#### Scenario: Wake detection when nothing is playing returns paused:false

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** no audio is playing (resolver state is `idle` or `stopped`)
- **AND** no chime is currently firing
- **THEN** the satellite still POSTs to `/listening/start`
- **AND** the orchestrator returns `{paused: false}` (the resolver's pause is a no-op on idle)
- **AND** the satellite opens the VAD-endpointed capture immediately

#### Scenario: Wake detection during a firing chime ducks the chime (sounddevice backend)

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** a timer chime is currently playing on the satellite's sounddevice backend (e.g. `plug_C50_chime` on Pi)
- **THEN** the satellite POSTs to `/listening/start`
- **AND** the orchestrator instructs the satellite to attenuate the chime by approximately 20 dB
- **AND** the satellite stops the in-flight sd.play and replays the same PCM scaled down by the requested dB
- **AND** the orchestrator returns `{paused: false, chime_ducked: true}` to the satellite
- **AND** the chime continues playing at the attenuated level through the capture window
- **AND** the satellite opens the VAD-endpointed capture immediately

#### Scenario: Wake detection during a firing chime silences the chime (aplay backend)

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** a timer chime is currently playing on the satellite's aplay backend (e.g. UTM dev mirror, where sounddevice fails to open the chime device)
- **THEN** the satellite POSTs to `/listening/start`
- **AND** the orchestrator instructs the satellite to attenuate the chime
- **AND** the satellite (lacking live volume control on aplay) silences the chime via the existing `/chime/stop` mechanism instead
- **AND** the orchestrator returns `{paused: false, chime_ducked: true}` to the satellite (the differentiated response shape is preserved regardless of backend)
- **AND** the satellite opens the VAD-endpointed capture immediately
- **AND** the post-listen restore path detects the chime is no longer active (silenced, not paused) and is a no-op for the restore — the chime does NOT restart from the beginning

#### Scenario: Chime attenuation is restored after the listening window completes

- **WHEN** a wake-driven listening window has ducked an in-flight chime
- **AND** the orchestrator's `/listen` pipeline resolves
- **AND** the resolved command is NOT a chime-silencing command
- **THEN** the orchestrator restores the chime sink to its pre-duck level
- **AND** the chime continues playing audibly until its natural end

#### Scenario: Wake detection while Spotify is playing pauses via the Spotify Web API

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** `current_provider == Spotify` (a successful `play_spotify` set this earlier)
- **AND** no chime is currently firing
- **THEN** the satellite POSTs to `/listening/start`
- **AND** the orchestrator calls `PUT /v1/me/player/pause` on the named "Radiobox" Spotify Connect device
- **AND** the orchestrator does NOT call the resolver's `/pause` endpoint (the resolver only owns BBC content)
- **AND** the orchestrator returns `{paused: true, source: "spotify"}` to the satellite
- **AND** the satellite opens the VAD-endpointed capture immediately

#### Scenario: Spotify pause failure does not fail /listening/start

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** `current_provider == Spotify`
- **AND** the Spotify pause attempt fails (degraded client, no active device, transport error)
- **THEN** the orchestrator logs the failure at WARN level
- **AND** the orchestrator returns `{paused: false, source: "spotify"}` to the satellite with HTTP 200
- **AND** the satellite opens the VAD-endpointed capture immediately (the wake window does not block on Spotify health)

#### Scenario: Pause preserves podcast playback position

- **WHEN** a podcast is playing (Tier 1 RSS)
- **AND** wake detection triggers pause
- **THEN** mpv pauses at the current playback position
- **AND** the position is preserved for a subsequent unpause

#### Scenario: Live-radio pause-and-unpause survives a long voice pipeline

- **WHEN** live radio is playing (Tier 2 HLS, e.g. BBC Radio 4)
- **AND** wake detection triggers pause via `/listening/start`
- **AND** the full voice pipeline (capture + STT + LLM + execute + TTS) takes 8–12 s wall-clock
- **AND** the resolved command is NOT in the no-unpause guard set
- **THEN** the orchestrator's implicit unpause attempts `resolve::unpause()` after the pipeline completes
- **AND** mpv either resumes from the paused position or skips to the live edge if HLS segments have rotated
- **AND** the user-perceived outcome is "audio comes back" rather than a permanent silence
- **AND** if mpv cannot resume at all, the failure is logged and audio remains stopped (user can recover with a voice command)

### Requirement: Audio automatically unpauses after voice pipeline completes

After the orchestrator's voice pipeline finishes processing a `/listen` request, the orchestrator SHALL unpause audio playback UNLESS the resolved command falls into the no-unpause guard set defined in the `playback` capability. The unpause path SHALL branch on `current_provider`: when `Spotify`, resume via `PUT /v1/me/player/play` (no body); when `Bbc`, call the resolver's `/unpause` endpoint. Unpause failures SHALL be logged at WARN and SHALL NOT change the `/listen` response.

#### Scenario: Unpause after non-playback-control commands

- **WHEN** the voice pipeline resolves to a `Search`, `NowPlaying`, or volume-change command
- **AND** audio was paused by a prior `/listening/start`
- **THEN** the orchestrator calls the resolver's `/unpause` endpoint after any TTS readout completes
- **AND** audio unpauses (from the paused position, or from live edge for stale HLS)

#### Scenario: No unpause after explicit Stop command

- **WHEN** the voice pipeline resolves to `PlaybackAction::Stop`
- **AND** audio was paused by a prior `/listening/start`
- **THEN** the orchestrator does NOT call the resolver's `/unpause` endpoint
- **AND** playback remains stopped as the user intended

#### Scenario: No unpause after explicit Pause command

- **WHEN** the voice pipeline resolves to `PlaybackAction::Pause`
- **AND** audio was paused by a prior `/listening/start`
- **THEN** the orchestrator does NOT call the resolver's `/unpause` endpoint
- **AND** playback remains paused as the user intended

#### Scenario: No unpause after new Play command replaces content

- **WHEN** the voice pipeline resolves to a `LiveStation`, `Podcast`, `Programme`, or `PlaybackAction::Resume` command
- **AND** audio was paused by a prior `/listening/start`
- **THEN** the orchestrator does NOT call the resolver's `/unpause` endpoint
- **AND** the new playback starts via the normal `/play` path (the prior paused mpv is replaced)

#### Scenario: Unpause failure does not change /listen response

- **WHEN** the orchestrator attempts the implicit unpause
- **AND** the resolver is unreachable or returns an error
- **THEN** the orchestrator logs a warning at WARN level
- **AND** the `/listen` response is unchanged (status, body, and `ok: true` flag are as they would be without the unpause attempt)
- **AND** audio remains paused (user-recoverable via a subsequent voice command)

#### Scenario: Implicit unpause resumes Spotify when provider is Spotify

- **WHEN** the voice pipeline resolves to a `now_playing`, `weather_query`, `add_to_shopping_list`, or other diagnostic / non-disruptive command
- **AND** `current_provider == Spotify`
- **AND** Spotify was paused by a prior `/listening/start`
- **THEN** the orchestrator calls `PUT /v1/me/player/play` on the Spotify Web API (no body — resume the existing context)
- **AND** the orchestrator does NOT call the resolver's `/unpause` endpoint
- **AND** the Spotify Connect stream resumes from the paused position

### Requirement: Timer chime triggers volume ducking on the resolver

When a timer chime begins playing on the satellite, the orchestrator SHALL instruct the resolver to attenuate active playback volume by approximately 20 dB for the duration of the chime, then restore the original volume when the chime ends. This SHALL be a *volume* attenuation, NOT a pause — radio playback SHALL continue uninterrupted, only quieter.

This is a parallel triggering of the existing ducking-on-wake mechanism with two key differences:
1. The trigger is a timer firing on the orchestrator, not a wake-word detection on the satellite.
2. The mechanism is volume attenuation (preserving listening context), not pause/resume.

The wake-word ducking behaviour defined elsewhere in this capability SHALL remain unchanged.

#### Scenario: Chime fires while live radio is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is in `playing` state with live BBC Radio 4
- **THEN** the orchestrator POSTs to the resolver's volume-attenuate endpoint with delta=-20dB
- **AND** the satellite plays the chime WAV via its dedicated chime sink
- **AND** when the chime completes, the orchestrator POSTs to the resolver to restore the original volume
- **AND** mpv is never paused; playback position is unaffected

#### Scenario: Chime fires while no audio is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is in `idle` state
- **THEN** the orchestrator skips the duck/restore exchanges entirely
- **AND** the satellite plays the chime WAV via its dedicated chime sink

#### Scenario: Chime fires while a podcast is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is playing a podcast (Tier 1 RSS, mpv with seekable position)
- **THEN** the orchestrator instructs volume attenuation as for live radio
- **AND** the podcast continues playing at reduced volume during the chime
- **AND** the podcast position is unaffected by the chime
- **AND** original volume is restored when the chime ends

#### Scenario: Restore-volume failure does not change chime outcome

- **WHEN** a chime fires and the duck succeeds
- **AND** the chime completes
- **AND** the restore-volume call to the resolver fails (e.g. resolver crashed mid-chime)
- **THEN** the orchestrator logs a WARN-level diagnostic
- **AND** the chime is reported as completed in the orchestrator's logs
- **AND** the user-visible state is "audio is quieter than expected" (recoverable via voice command)

