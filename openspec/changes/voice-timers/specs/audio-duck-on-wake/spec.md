## ADDED Requirements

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
