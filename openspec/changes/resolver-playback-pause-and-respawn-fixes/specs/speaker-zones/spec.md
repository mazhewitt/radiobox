## ADDED Requirements

### Requirement: A zone reroute keeps a paused stream paused

When BBC content is paused, moving it to another zone SHALL keep it paused. This covers an explicit zone switch and the automatic fallback to the `kitchen` zone when the living-room receiver drops. The moved content SHALL NOT become audible on the new zone until the next `/unpause`. That `/unpause` SHALL resume the same content on the new zone without a new `/play`, with on-demand content near its paused position. Content that was playing when it was moved SHALL keep playing, as today.

A voice zone switch still ends playing. The orchestrator pauses playback for the listen window on every wake and resumes it at the end of the window. The zone switch SHALL NOT cancel that resume, so the moved content starts on the new zone after the spoken reply.

#### Scenario: Switching zones while paused stays paused

- **WHEN** a BBC episode is paused on the `kitchen` zone (the user said "pause")
- **AND** the zone is switched to `living_room` and the receiver is reachable
- **THEN** the content moves to the `living_room` sink and stays paused, with no audio on either zone
- **AND** `/state` reports `paused`
- **AND** a later `/unpause` resumes the episode on the `living_room` sink near its paused position, without a new `/play`

#### Scenario: A living-room drop while paused falls back to the kitchen paused

- **WHEN** content is paused on the `living_room` zone
- **AND** the `pyatv` sidecar reports the AirPlay session dropped
- **THEN** the resolver moves the content back to the `kitchen` sink and it stays paused
- **AND** a later `/unpause` resumes it on the `kitchen` sink

#### Scenario: A voice zone switch resumes after the reply

- **WHEN** BBC Radio 4 is playing on the `kitchen` zone
- **AND** the user wakes the box and says "set the speaker to the living room"
- **THEN** the content moves to the `living_room` sink while still paused for the listen window
- **AND** when the listen window ends after the spoken reply, the orchestrator's usual end-of-listen resume starts it playing on the `living_room` sink

## MODIFIED Requirements

### Requirement: Voice command selects the active content zone with live re-routing

The system SHALL let the user select which zone plays content by voice — phrasings of the form "set/put/move the speaker/audio/music to {the living room | the kitchen}" (and "play this in the {living room|kitchen}"). On selection, the resolver SHALL move the currently-playing content onto the target zone's sink. Spotify content SHALL be moved WITHOUT restarting librespot: its stream node is retargeted onto the new sink. BBC content SHALL be moved by killing mpv and respawning it on the target zone's sink, because WirePlumber does not relocate a running mpv's stream (verified 2026-06-09): on-demand content resumes at its current position, rounded down to the whole second, and live radio rejoins the live edge. Subsequent content playback SHALL start on the selected zone.

A short audible gap during the move is acceptable; librespot SHALL NOT be killed or exit as a result of the move.

#### Scenario: Switch in-flight playback to the living room

- **WHEN** BBC Radio 4 is playing on the `kitchen` zone
- **AND** the user says "set the speaker to the living room"
- **THEN** the resolver kills mpv and respawns it on the `living_room` (Onkyo) sink at the live edge
- **AND** audio resumes from the Onkyo
- **AND** the active zone is now `living_room`

#### Scenario: Switch an in-flight BBC episode keeps its position

- **WHEN** a BBC on-demand episode is playing on the `kitchen` zone at 2 minutes 5.7 seconds in
- **AND** the user says "set the speaker to the living room"
- **THEN** the resolver kills mpv and respawns it on the `living_room` (Onkyo) sink starting at 2 minutes 5 seconds
- **AND** `/state` reports the same episode `playing`

#### Scenario: Switch in-flight Spotify back to the kitchen

- **WHEN** Spotify is playing on the `living_room` zone via librespot
- **AND** the user says "set the speaker to the kitchen"
- **THEN** the resolver moves the librespot content node onto the `kitchen` (XVF) sink
- **AND** librespot is not restarted
- **AND** the active zone is now `kitchen`

#### Scenario: Newly started content opens on the selected zone

- **WHEN** the active zone is `living_room` and nothing is playing
- **AND** the user starts BBC Radio 4
- **THEN** playback begins on the `living_room` (Onkyo) sink
