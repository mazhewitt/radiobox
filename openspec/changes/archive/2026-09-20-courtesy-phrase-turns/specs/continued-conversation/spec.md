## ADDED Requirements

### Requirement: A bare courtesy reply closes the follow-up window silently

A reply captured in the follow-up window that is a bare courtesy phrase (the `speech-understanding` closed courtesy set, e.g. "thank you", "thanks", "cheers") SHALL close the window and run nothing, WITHOUT the brief spoken acknowledgement a dismissal receives — the user is signing off, and an "Okay." would talk over them. It is checked after the stop and dismissal classes, so negated forms ("no thank you", "no thanks") keep their dismissal meaning. Playback ducked for the window SHALL be restored exactly as for a dismissal.

#### Scenario: Thank-you inside an open window closes it without an ack

- **WHEN** the follow-up window is open
- **AND** the user replies "thank you"
- **THEN** the window closes, nothing runs and nothing is spoken
- **AND** ducked playback is restored

#### Scenario: A negated courtesy reply is still a dismissal

- **WHEN** the follow-up window is open
- **AND** the user replies "no thank you"
- **THEN** the reply is handled as a dismissal (window closed, brief ack), not as a courtesy sign-off
