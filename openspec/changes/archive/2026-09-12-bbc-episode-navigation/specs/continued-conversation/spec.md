## ADDED Requirements

### Requirement: A clarification may declare what a dismissal does

A clarification that opens a follow-up window MAY declare a dismissal fallback: an action to run when the reply is a class-1 dismissal ("no", "nothing", "not that", and similar). When a fallback is declared, a dismissal SHALL close the window and run the fallback action in the same conversation with a bumped epoch, instead of running nothing. When no fallback is declared, a dismissal SHALL behave exactly as today: close the window, brief acknowledgement, run nothing. A stop command SHALL still resolve source-independently ahead of the dismissal check, and silence until the deadline SHALL still close the window silently regardless of any fallback.

#### Scenario: Dismissal runs the declared fallback

- **WHEN** the follow-up window was opened by a yes/no offer whose fallback is "play the latest episode"
- **AND** the user replies "no"
- **THEN** the window closes and the latest episode plays

#### Scenario: Windows without a fallback are unchanged

- **WHEN** the follow-up window was opened by a "which station?" clarification with no fallback
- **AND** the user replies "no"
- **THEN** the window closes with a brief acknowledgement and nothing runs

#### Scenario: Stop still wins over a fallback

- **WHEN** a window with a declared fallback is open and prior playback is ducked underneath
- **AND** the user says "stop"
- **THEN** playback stops, the window closes, and the fallback does not run

#### Scenario: Deadline expiry ignores the fallback

- **WHEN** a window with a declared fallback reaches its deadline with no reply
- **THEN** the window closes silently and the fallback does not run
