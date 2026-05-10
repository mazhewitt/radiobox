# audio-duck-on-wake Specification

## Purpose
Defines the audio ducking behavior when wake-word detection triggers, including pausing playback before capture and automatically unpausing after voice processing completes.
## Requirements
### Requirement: Wake-word detection triggers audio pause before utterance capture

When the wake-word service detects a wake word above the configured confidence threshold while audio is playing, the service SHALL pause audio playback before capturing the utterance window. The pause SHALL be mediated through the orchestrator so the satellite maintains a single dependency.

#### Scenario: Wake detection pauses active playback before capture

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** audio is currently playing (resolver state is `playing`)
- **THEN** the satellite POSTs to the orchestrator's `/listening/start` endpoint with a default 500 ms timeout
- **AND** the orchestrator forwards a pause request to the resolver
- **AND** the resolver pauses mpv playback via IPC
- **AND** the orchestrator returns `{paused: true}` to the satellite
- **AND** the satellite begins the earcon playback only after receiving the pause acknowledgement

#### Scenario: Wake detection when nothing is playing skips pause

- **WHEN** OpenWakeWord reports a detection above threshold
- **AND** no audio is playing (resolver state is `idle` or `stopped`)
- **THEN** the satellite still POSTs to `/listening/start`
- **AND** the orchestrator returns `{paused: false}` (the resolver's pause is a no-op on idle)
- **AND** the satellite proceeds with the earcon and capture as normal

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

### Requirement: Earcon plays after pause to signal "speak now"

After the pause is acknowledged (or after a short timeout if the pause request fails), the satellite SHALL play a short earcon WAV via its audio output to signal to the user that the system is ready for their command. The satellite SHALL block on the earcon completing (`sounddevice.wait()` or equivalent) before opening the capture window — otherwise the boop is recorded as the first ~250 ms of the dispatched WAV.

#### Scenario: Boop plays to completion before capture starts

- **WHEN** the satellite receives a 200 response from `/listening/start`
- **THEN** the satellite plays the earcon WAV via `sounddevice.play()`
- **AND** calls `sounddevice.wait()` to block until the earcon finishes
- **AND** the user hears a short ~250 ms "boop" sound
- **AND** the 4-second capture window begins strictly after the boop has finished playing

#### Scenario: Boop plays even when pause fails or times out

- **WHEN** the satellite's POST to `/listening/start` fails or exceeds the configured timeout
- **THEN** the satellite logs a warning including the failure reason
- **AND** still plays the earcon WAV to completion
- **AND** proceeds with the capture window as normal
- **AND** the capture may contain audio bleed (degraded but functional)

#### Scenario: Boop failure does not crash the wake loop

- **WHEN** `sounddevice.play()` fails (e.g. no output device in fixture/CI mode)
- **THEN** the satellite logs the failure at WARN level
- **AND** continues to the capture step without crashing
- **AND** the wake loop remains running for subsequent detections

### Requirement: Audio automatically unpauses after voice pipeline completes

After the orchestrator's voice pipeline finishes processing a `/listen` request, the orchestrator SHALL unpause audio playback on the resolver UNLESS the resolved command falls into the no-unpause guard set defined in the `playback` capability.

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

### Requirement: Wake-word detection does not duck a firing chime

If a wake-word detection occurs while a timer chime is firing, the orchestrator SHALL NOT pause the chime as part of the standard wake-word pause flow. The chime SHALL continue playing through wake-word capture so the user's "stop" utterance can silence it via the orchestrator's chime context override (a single inline check at the top of `process_resolved_listen` that swaps `playback_control(stop)` for chime silence whenever `chime.is_active()` is true).

#### Scenario: Wake-word during chime preserves chime audibility

- **WHEN** a chime is playing
- **AND** the wake word is detected and `/listening/start` is called
- **THEN** the orchestrator does NOT pause the chime
- **AND** the radio (if ducked) remains ducked
- **AND** the satellite still plays its earcon and opens the capture window
- **AND** if Gemma resolves the captured utterance to `playback_control(action="stop")`, the orchestrator's chime context override silences the chime instead of stopping the radio

