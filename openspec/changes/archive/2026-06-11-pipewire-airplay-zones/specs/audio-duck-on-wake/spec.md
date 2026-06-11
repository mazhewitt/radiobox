## MODIFIED Requirements

### Requirement: Timer chime triggers volume ducking on the resolver

When a timer chime begins playing on the satellite, the orchestrator SHALL instruct the resolver to attenuate active playback volume by approximately 20 dB for the duration of the chime, then restore the original volume when the chime ends. This SHALL be a *volume* attenuation, NOT a pause — radio playback SHALL continue uninterrupted, only quieter.

This is a parallel triggering of the existing ducking-on-wake mechanism with two key differences:
1. The trigger is a timer firing on the orchestrator, not a wake-word detection on the satellite.
2. The mechanism is volume attenuation (preserving listening context), not pause/resume.

The wake-word ducking behaviour defined elsewhere in this capability SHALL remain unchanged.

The orchestrator SHALL issue the duck/restore exchanges unconditionally whenever content is playing; the decision of whether to actually attenuate is owned by the resolver and gated on the active content zone (see capability `speaker-zones`). When content is on the `living_room` zone, the resolver SHALL treat the duck as a no-op (voice feedback plays in the kitchen, a different room), and SHALL report that no ducking occurred. When content is on the `kitchen` zone, the resolver SHALL attenuate as described above. A no-op duck SHALL NOT change the chime outcome or the orchestrator's completion reporting.

The resolver SHALL resolve the active zone atomically with the duck action, serialized against zone switching, so that a zone change cannot interleave between the gate decision and the attenuation. A `/volume/restore` SHALL undo only an attenuation that a prior `/volume/duck` actually applied: if the zone was `living_room` at duck time (no-op), restore is also a no-op even if the zone has since changed to `kitchen`; if the zone was `kitchen` at duck time, restore undoes that attenuation even if the zone has since changed to `living_room`. This keeps the duck/restore pair balanced across a mid-chime zone switch.

#### Scenario: Chime fires while live radio is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is in `playing` state with live BBC Radio 4 on the `kitchen` zone
- **THEN** the orchestrator POSTs to the resolver's volume-attenuate endpoint with delta=-20dB
- **AND** the satellite plays the chime WAV via its dedicated chime sink
- **AND** when the chime completes, the orchestrator POSTs to the resolver to restore the original volume
- **AND** mpv is never paused; playback position is unaffected

#### Scenario: Chime fires while content plays in the living room

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is `playing` with content on the `living_room` zone
- **THEN** the orchestrator still POSTs the volume-attenuate request
- **AND** the resolver does not attenuate the content (no-op, `ducked: false`)
- **AND** the satellite plays the chime WAV on the kitchen chime sink at full chime volume
- **AND** the living-room content volume is unaffected

#### Scenario: Chime fires while no audio is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is in `idle` state
- **THEN** the orchestrator skips the duck/restore exchanges entirely
- **AND** the satellite plays the chime WAV via its dedicated chime sink

#### Scenario: Chime fires while a podcast is playing

- **WHEN** a timer fires on the orchestrator
- **AND** the resolver is playing a podcast (Tier 1 RSS, mpv with seekable position) on the `kitchen` zone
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
