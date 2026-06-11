## MODIFIED Requirements

### Requirement: Speaker EQ adapts to the content being played

On a successful play, the orchestrator SHALL classify the content as either **music**
or **speech** and switch the connected speaker's equaliser to the preset configured
for that profile, so spoken content is rendered with a speech-tuned curve and music
with a music-tuned curve. Classification SHALL be evaluated on the play that starts
the content. The switch SHALL be applied as a side effect that does NOT gate, delay,
or alter the playback itself.

The A10 LinkPlay EQ switch SHALL be gated on the active content zone (see capability
`speaker-zones`). EQ control SHALL be applied only when the active zone is `kitchen`
(the A10 is the live speaker). When the active zone is `living_room` (content is on the
Onkyo over AirPlay), the orchestrator SHALL NOT send EQ commands to the A10 — the A10
is silent and the Onkyo's rendering is not controlled by this path. On switching the
active zone back to `kitchen`, the next play (or zone switch) SHALL re-apply EQ for the
current content as normal.

#### Scenario: Playing a music station selects the music preset

- **WHEN** a successful play starts a BBC music station (e.g. Radio 1)
- **AND** the active content zone is `kitchen`
- **THEN** the orchestrator switches the speaker EQ to the configured music preset (default `Dance`)

#### Scenario: Playing a speech station selects the speech preset

- **WHEN** a successful play starts a BBC talk station (e.g. Radio 4)
- **AND** the active content zone is `kitchen`
- **THEN** the orchestrator switches the speaker EQ to the configured speech preset (default `Spoken Word`)

#### Scenario: No EQ command is sent when content is on the living room

- **WHEN** a successful play starts while the active content zone is `living_room`
- **THEN** the orchestrator sends no `EQOn`/`EQLoad` command to the A10
- **AND** playback on the Onkyo is unaffected
