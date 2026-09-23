## ADDED Requirements

### Requirement: Starting a timer silences an active chime

When a timer chime is firing (`chime.is_active()`) and the user starts a new timer, the system SHALL silence the chime (`chime.silence()`, which POSTs satellite `/chime/stop`) and SHALL then start the new timer as usual. The spoken start acknowledgement SHALL be unchanged, with no extra phrase. The orchestrator SHALL NOT restore the volume itself. The chime task's restore step un-ducks the radio, so duck and restore stay balanced. When no chime is active, starting a timer SHALL behave exactly as before.

#### Scenario: Starting a timer while the chime rings silences it

- **WHEN** a chime is active
- **AND** the user says "set a 10 minute timer"
- **THEN** the orchestrator calls `chime.silence()`
- **AND** a new 10-minute timer is running
- **AND** the response carries the normal start acknowledgement
- **AND** a ducked radio is restored by the chime task's restore step

#### Scenario: Starting a timer with no chime active is unchanged

- **WHEN** no chime is active
- **AND** the user says "set a 10 minute timer"
- **THEN** no `/chime/stop` is sent
- **AND** the timer starts with the normal acknowledgement
