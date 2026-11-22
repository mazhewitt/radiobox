# speaker-warmup Specification

## Purpose

The kitchen amplifier's signal-sensing input gate closes after ~2 minutes of silence, causing the first phoneme of a reply to be clipped if no signal precedes it. The speaker-warmup system plays an inaudible low-frequency signal before spoken output when the gate is likely to be closed, ensuring replies are audible from their first phoneme.

## Requirements

### Requirement: Wake detection warms the speaker before the spoken reply

When the wake-word service detects a wake word above the configured confidence threshold, the satellite SHALL begin playing a warm-up keep-alive signal to the kitchen sink immediately at wake detection, so that the amplifier's signal-sensing input gate is open before result playback (canned confirmation or piper TTS) begins. The warm-up SHALL start within 250 ms of wake detection. It SHALL sustain signal until result playback is observed to start, or — where playback start is not locally observable — until a bounded timeout that is long enough to cover ASR + intent latency AND the reply's own synthesis/dispatch latency (i.e. at least 6 s). The warm-up MUST NOT be torn down at a point that still precedes the first phoneme reaching the sink (e.g. a pre-synthesis dispatch signal); a low-level warm-up overlap under the beginning of the reply is acceptable, a clipped reply head is not. The warm-up SHALL NOT delay wake capture, `/listening/start`, or `/listen` dispatch. If `/listening/start` reports that audio was already playing (`paused` or `chime_ducked`), the satellite SHALL stop the warm-up at once instead, since the gate is already open.

#### Scenario: First turn after sustained silence is audible from the first phoneme

- **WHEN** the kitchen has been free of playback long enough for the amplifier's input gate to re-arm
- **AND** the user speaks a wake word followed by a command
- **THEN** the satellite starts the warm-up signal at wake detection
- **AND** the spoken reply is audible in the room from its first phoneme (no head clipping)

#### Scenario: Warm-up skipped while audio is already playing

- **WHEN** a wake word is detected while content (radio, podcast, Spotify, chime) is playing
- **THEN** the satellite stops the warm-up signal as soon as `/listening/start` reports that audio was already playing (`paused` or `chime_ducked`), so at most a brief, inaudible overlap under the program material is emitted (the gate is already open)
- **AND** the duck/pause path proceeds unchanged, without waiting on the warm-up

#### Scenario: Warm-up stops when the turn produces no spoken output

- **WHEN** a wake capture bails with no speech, or the turn resolves without any spoken reply
- **THEN** the warm-up signal stops at its bounded timeout
- **AND** the kitchen returns to silence

### Requirement: Non-wake spoken output is preceded by a warm-up lead-in

Spoken output that is not preceded by a wake word (WhatsApp-initiated TTS, timer chimes, and any other orchestrator-triggered speech) SHALL be preceded by a warm-up lead-in when no audio is currently playing, sufficient for the amplifier's input gate to open before the first phoneme (or chime onset) plays. The added latency to audible output SHALL NOT exceed 2.5 s, and the head of the spoken content SHALL NOT be sacrificed to reduce that latency.

#### Scenario: WhatsApp-initiated reply after idle is audible from the first phoneme

- **WHEN** a WhatsApp text turn produces a spoken reply
- **AND** the kitchen has been idle long enough for the input gate to re-arm
- **THEN** a warm-up lead-in plays before the TTS
- **AND** the TTS is audible in the room from its first phoneme

#### Scenario: Timer chime after idle is heard from its onset

- **WHEN** a timer chime fires after the kitchen has been idle long enough for the input gate to re-arm
- **THEN** the chime is preceded by a warm-up lead-in
- **AND** the chime is audible from its first cycle

#### Scenario: No added latency when the chain is warm

- **WHEN** non-wake spoken output is triggered while audio is playing or within the recently-played skip window
- **THEN** the output plays immediately with no warm-up lead-in

### Requirement: The warm-up signal is unobtrusive and effective

The warm-up signal SHALL be quiet enough not to be noticed as program material in the room (low-level shaped noise or a low-frequency tone around 40 Hz), and SHALL carry enough energy after any high-pass filtering in the output chain for the amplifier's signal detector to register it within ~1 s. Signals below ~20 Hz SHALL NOT be used (high-pass filtering may strip them before the detector). The warm-up SHALL NOT trigger wake-word detection, SHALL NOT degrade ASR of the in-flight command, and SHALL NOT appear as content in playback state reported to users.

#### Scenario: Warm-up does not disturb the room

- **WHEN** the warm-up signal plays in an otherwise quiet kitchen
- **THEN** a person in the room does not perceive it as audible program content (at most a faint noise floor comparable to amplifier idle hiss)

#### Scenario: Warm-up does not break the voice turn it protects

- **WHEN** the warm-up signal plays concurrently with wake capture of the user's command
- **THEN** ASR transcription quality of the command is unaffected
- **AND** no additional wake detection is triggered by the warm-up signal

### Requirement: Warm-up is skipped inside the amplifier re-arm window

The system SHALL track when kitchen playback last produced signal and SHALL skip the warm-up when the elapsed idle time is safely inside the amplifier's measured re-arm window (the idle duration after which the input gate closes again). The skip window SHALL be configurable and SHALL default to a conservative value derived from the measured re-arm time; if the re-arm time is unknown at deploy time, the warm-up SHALL run on every eligible trigger (warming an open gate is harmless).

#### Scenario: Rapid follow-up turn skips warm-up

- **WHEN** a second voice turn begins shortly after a previous turn's reply finished playing
- **AND** the elapsed idle time is inside the configured skip window
- **THEN** no warm-up signal is played
- **AND** the reply is still audible from its first phoneme
