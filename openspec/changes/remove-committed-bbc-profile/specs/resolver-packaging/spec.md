## ADDED Requirements

### Requirement: BBC session material is never tracked in version control

BBC session material — browser profiles (e.g. Chromium user-data directories),
cookie stores, saved-login databases, and captured storage state
(`bbc-storage-state*.json`) — SHALL NOT be tracked in the repository. The repo
SHALL carry an automated guard, run as part of `make test-local`, that fails
when any tracked path matches a known browser-profile or session-artifact
pattern.

#### Scenario: Guard rejects a tracked browser profile

- **WHEN** a change adds a file under a Chromium profile directory (such as
  `resolver/.bbc-profile/Default/Cookies`) to version control
- **THEN** `make test-local` fails, naming the offending tracked path and the
  pattern it matched

#### Scenario: Guard rejects tracked storage state

- **WHEN** a change adds `bbc-storage-state.json` (or any
  `bbc-storage-state*.json`) to version control
- **THEN** `make test-local` fails, naming the offending tracked path

#### Scenario: Clean tree passes

- **WHEN** no tracked path matches a session-artifact pattern
- **THEN** the guard exits successfully and adds no meaningful time to
  `make test-local`
