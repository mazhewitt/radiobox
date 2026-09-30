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
