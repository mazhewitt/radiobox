# browser-control

## MODIFIED Requirements

### Requirement: Report browser application state and playback
The service SHALL report the current browser authentication state, page context, and playback state via the `/status` endpoint. Infrastructure readiness (VPN, browser process) is reported separately via the `/health` endpoint.

#### Scenario: Status with authenticated session and active playback
- **WHEN** a GET request is made to `/status`
- **AND** the browser is authenticated with a valid BBC ID session
- **AND** a BBC Sounds page is loaded with media playing
- **THEN** the response includes `{ "session": { "authenticated": true, "email": "user@example.com" }, "page": { "url": "https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm", "title": "BBC Radio 4 FM" }, "playback": { "state": "playing", "mediaTime": 120.5, "duration": null, "source": "https://..." } }`
- **AND** the HTTP status is 200

#### Scenario: Status with unauthenticated session
- **WHEN** a GET request is made to `/status`
- **AND** the browser is not authenticated (no BBC ID session)
- **THEN** the response includes `{ "session": { "authenticated": false, "email": null }, "page": { ... }, "playback": { ... } }`
- **AND** the HTTP status is 200

#### Scenario: Status when no page is loaded
- **WHEN** a GET request is made to `/status`
- **AND** the browser is running but no page has been navigated to (or home page is blank)
- **THEN** the response includes `{ "session": { ... }, "page": { "url": null, "title": null }, "playback": { "state": "idle" } }`
- **AND** the HTTP status is 200

#### Scenario: Status during playback transition
- **WHEN** a GET request is made to `/status`
- **AND** playback state is transitioning (media element present, seeking, or buffering)
- **THEN** the response includes `{ "playback": { "state": "loading", "mediaTime": ..., "duration": ..., "source": ... } }`
- **AND** the HTTP status is 200

#### Scenario: Status with playback error
- **WHEN** a GET request is made to `/status`
- **AND** the media element has encountered an error (e.g., codec unsupported, network timeout, or DRM failure)
- **THEN** the response includes `{ "playback": { "state": "error", "error": { "code": <error-code>, "message": "..." } } }`
- **AND** the HTTP status is 200

#### Scenario: Status when paused
- **WHEN** a GET request is made to `/status`
- **AND** playback is paused
- **THEN** the response includes `{ "playback": { "state": "paused", "mediaTime": 45.0, "duration": 3600.0, "source": "..." } }`
- **AND** the HTTP status is 200
