# content-aware-eq delta

## MODIFIED Requirements

### Requirement: The EQ preset is applied on every play

The orchestrator SHALL send the EQ commands on every successful play (subject
to the zone gate), regardless of whether the newly-classified profile matches
the previous play's. No profile state is remembered between plays. This
guarantees the speaker's EQ re-arms after a power-cycle (the speaker ships
with EQ globally off) even when the user keeps listening to the same content
class.

#### Scenario: Consecutive same-profile plays each re-apply the EQ

- **WHEN** two speech plays start in succession with no intervening music play
- **THEN** the speaker EQ commands are sent on both plays

#### Scenario: EQ re-arms after a speaker power-cycle

- **WHEN** the speaker is power-cycled (EQ resets to globally off) and the next
  play is the same content class as the last play before the cycle
- **THEN** the orchestrator still sends `EQOn` + `EQLoad`, restoring the EQ

### Requirement: EQ switching is best-effort and never affects playback

Switching the speaker EQ SHALL be best-effort and asynchronous: it SHALL NOT
add latency to, block, or fail the play turn. If the speaker is unreachable,
slow, or returns an error, the orchestrator SHALL log a warning and continue;
the playback result SHALL be unaffected. Because EQ is applied on every play,
a failed attempt is naturally retried on the next play.

#### Scenario: Unreachable speaker does not break playback

- **WHEN** a play succeeds but the speaker's control endpoint is unreachable
- **THEN** the play turn completes normally and the failure is logged at warning level
- **AND** the next play retries the EQ application

### Requirement: EQ is controlled over the speaker's local HTTP API

The orchestrator SHALL control the EQ over the speaker's LinkPlay HTTP API on
the local LAN by issuing `EQOn` followed by `EQLoad:<preset>` to
`/httpapi.asp`. It SHALL prefer HTTPS and accept the speaker's self-signed
certificate, falling back to HTTP if HTTPS does not connect, and SHALL reuse
whichever scheme answered `EQOn` for the `EQLoad`. Preset names SHALL be
URL-encoded (they may contain spaces and `&`). These calls SHALL go directly
to the LAN address and SHALL NOT be routed through the VPN. `EQOn` SHALL be
sent on every play so the EQ re-arms after a speaker power-cycle (the speaker
ships with EQ globally off, where a loaded preset has no effect).

#### Scenario: Applying a profile enables EQ then loads the preset

- **WHEN** a play applies the speech profile
- **THEN** the orchestrator sends `EQOn` and then `EQLoad:Spoken Word` to the speaker's `/httpapi.asp`

#### Scenario: HTTPS is preferred with HTTP fallback

- **WHEN** the speaker serves its control API over HTTPS with a self-signed certificate
- **THEN** the orchestrator connects over HTTPS, accepts the certificate, and does not fall back to HTTP
