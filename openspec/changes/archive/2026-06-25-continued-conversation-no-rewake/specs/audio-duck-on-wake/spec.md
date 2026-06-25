## ADDED Requirements

### Requirement: The follow-up window holds the wake duck open across the turn boundary

When a turn opens a no-wake follow-up window, the system SHALL hold the existing wake-induced duck open across the clarifying prompt and the re-armed capture, rather than restoring playback at the end of the originating turn and re-ducking when the follow-up capture opens. The duck SHALL be restored exactly once, when the follow-up window closes — whether it closes on a resolved reply, on deadline expiry, or on a superseding wake.

This keeps the user from talking over un-ducked playback during a clarification, and avoids an audible playback-level bump in the gap between the prompt and the reply. It reuses the existing duck/restore mechanism owned by the orchestrator's listen-window state (absorbed into `Conversation`); it does not introduce a second ducking path.

#### Scenario: Duck is held across the prompt and the follow-up capture

- **WHEN** a turn ducks playback and then opens a follow-up window
- **THEN** playback remains ducked through the clarifying prompt and the re-armed capture
- **AND** there is no restore-then-re-duck bump between the original turn and the follow-up

#### Scenario: Duck is restored once when the follow-up closes

- **WHEN** the follow-up window closes (resolved reply, deadline expiry, or superseding wake)
- **THEN** the duck is restored exactly once
- **AND** playback returns to its pre-duck level
