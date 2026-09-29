## ADDED Requirements

### Requirement: A duck survives the resolver replacing mpv

While an attenuation applied by `/volume/duck` is in effect, a resolver-initiated replacement of mpv for the same content on the same zone (a watchdog or backoff respawn, a live-shim swap, or a seek that swaps streams) SHALL start the new mpv at the attenuated level. The duck SHALL end only as it does today, with `/volume/restore` when the chime ends, which returns playback to the pre-duck level. A fresh `/play` is not a replacement and is out of scope.

#### Scenario: A stall respawn during a timer chime stays quiet

- **WHEN** a timer chime has ducked live radio playing on the `kitchen` zone
- **AND** the stream stalls and the watchdog respawns mpv before the chime ends
- **THEN** the respawned stream plays at the attenuated level, not at full volume under the chime
- **AND** when the chime ends, `/volume/restore` returns playback to the pre-duck level
