# wake-word-loop spec delta: near-miss logging

## ADDED Requirements

### Requirement: Sub-threshold detector near-misses are logged without starting a turn
The satellite SHALL track near-miss episodes: a contiguous run of detector frames whose best score is at or above `RADIOBOX_WAKE_NEAR_MISS_FLOOR` (default **0.2**) and that never reaches the fire threshold (the configured confidence). When such an episode ends, the satellite SHALL emit one `wake.near_miss` span carrying `wake_confidence` (the episode's peak score, 4 dp) and `fire_threshold` (the confidence threshold in force). At most one `wake.near_miss` span SHALL be emitted per `RADIOBOX_WAKE_NEAR_MISS_INTERVAL_S` (default **30 s**), measured in detector frames. Episodes inside that interval are dropped. The span SHALL carry an empty `turn_id` (`""`). It SHALL NOT take a fresh turn_id or inherit the previous turn's. A near-miss SHALL NOT produce a wake-clip, a verifier call, an audio cue, `/listening/start`, a capture or a dispatch. It SHALL NOT change detection, patience, verifier, capture or cue behaviour. `RADIOBOX_WAKE_NEAR_MISS_FLOOR=0` SHALL disable near-miss logging. This exists because a wake attempt that never fires otherwise leaves no span and no clip (`.scratch/family-voice-recognition-gap/01`, Finding 3).

#### Scenario: A sub-threshold attempt is logged once
- **WHEN** the detector scores a run of frames between the floor and the fire threshold, peaking at 0.5, and then drops below the floor
- **THEN** exactly one `wake.near_miss` span is emitted with `wake_confidence` 0.5 and `fire_threshold` equal to the confidence threshold
- **AND** its `turn_id` is `""`
- **AND** no capture, clip, verifier score or dispatch happens

#### Scenario: An episode that reaches the threshold is a fire, not a near-miss
- **WHEN** a run of frames above the floor reaches the fire threshold
- **THEN** the normal wake path runs and no `wake.near_miss` span is emitted for that run

#### Scenario: Near-misses are rate-limited
- **WHEN** a second near-miss episode ends less than `RADIOBOX_WAKE_NEAR_MISS_INTERVAL_S` after the last emitted one
- **THEN** no span is emitted for it
- **AND** an episode ending after the interval is emitted again

#### Scenario: Floor zero disables near-miss logging
- **WHEN** `RADIOBOX_WAKE_NEAR_MISS_FLOOR=0`
- **THEN** no `wake.near_miss` span is ever emitted
