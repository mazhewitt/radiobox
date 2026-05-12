## MODIFIED Requirements

### Requirement: Wake-word detection triggers audio pause before utterance capture

When the wake-word service detects a wake word above the configured confidence threshold, the service SHALL always POST `/listening/start` to the orchestrator (in `alsa` mode only), regardless of the resolver state. The orchestrator SHALL apply the duck mediation appropriate to the current playback state:

- **Resolver playing media (live radio, podcast, programme)**: pause mpv via IPC and return `{paused: true}` to the satellite. The pause SHALL preserve playback position (for podcasts) or accept HLS edge-skip on resume (for live radio).
- **Resolver idle or stopped**: return `{paused: false}` — pause is a no-op.
- **A timer chime is currently firing**: attenuate the chime sink by approximately 20 dB for the duration of the wake-driven listening window, and return `{paused: false, chime_ducked: true}` to the satellite. The chime SHALL continue playing at the attenuated level so the user can still hear it; the attenuation makes the user's barge-in command audible to the mic. The orchestrator SHALL restore the chime's original level after `/listen` resolves, in the same way music playback is unpaused, UNLESS the resolved command silenced the chime via the chime context override. **Backend caveat**: on hardware where the chime backend is `aplay` (no live volume control — aplay can't seek or scale a playing stream), the "attenuate" SHALL degrade to a graceful silence-during-listen: the satellite SHALL stop the in-flight chime when ducking is requested, and SHALL NOT restart it on restore (aplay can only restart from the beginning, which is worse UX than letting the chime end early). On hardware where the backend is `sounddevice` (PortAudio with a writable PCM buffer — e.g. the Pi's `plug_C50_chime`), full live attenuation works and the chime continues playing at the reduced level. Both branches return `chime_ducked:true` and execute the restore-or-silence-aware unpause path; the difference is purely the audible chime envelope during the listen window.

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

## REMOVED Requirements

### Requirement: Earcon plays after pause to signal "speak now"

**Reason**: The earcon (boop) no longer fires after pause. Under the unified barge-in policy, capture opens immediately after `/listening/start` resolves with no audio interlude, so one-shot phrasing ("hey jarvis play radio 4") is captured intact. The boop is reframed as a late cue that fires only on no-speech bail-out, and that requirement now lives in the `wake-word-loop` capability under "Late-boop cue on no-speech bail-out in alsa mode".

**Migration**: All scenarios that asserted `sounddevice.wait()` blocking before capture-open SHALL be removed or replaced with assertions that capture opens immediately after `/listening/start` resolves. The `boop.wav` asset is retained and reused at the new late-boop trigger point — no manifest change. Tests that asserted "boop plays even when pause fails or times out" SHALL be re-pointed at the late-boop trigger (no-speech bail) defined in the `wake-word-loop` capability.

### Requirement: Wake-word detection does not duck a firing chime

**Reason**: Under the unified barge-in policy, wake-word detection SHALL always trigger duck mediation, including during a firing chime. The chime is now attenuated (not paused) during the wake-driven listening window so the user's barge-in command is audible to the mic, and the chime is restored after the pipeline resolves. The replacement behaviour is defined in this capability's modified "Wake-word detection triggers audio pause or chime attenuation before utterance capture" requirement.

**Migration**: The orchestrator's chime context override (the inline `chime.is_active()` check at the top of `process_resolved_listen` that swaps `playback_control(stop)` for chime silence) SHALL be preserved — "stop" during a chime still silences the chime rather than the radio. What changes is the chime's audibility *during* the capture window: it now plays at an attenuated level rather than at full level. Tests that asserted "chime keeps playing at full volume during wake capture" SHALL be updated to assert chime attenuation, and the chime context override scenarios SHALL be re-verified to ensure they fire correctly under the new audibility regime.
