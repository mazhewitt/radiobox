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
