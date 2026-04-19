## ADDED Requirements

### Requirement: Playback verbs as first-class endpoints
The service SHALL expose playback as intent-level verbs, so callers can start, pause, and stop BBC Sounds media without knowing page-specific ARIA labels.

#### Scenario: Play on a loaded BBC Sounds play page
- **WHEN** a BBC Sounds play page is loaded (live or on-demand)
- **AND** a POST request is made to `/playback/play` with an empty body
- **THEN** the service locates the play/pause control via the a11y tree using an approved set of accessible names (e.g., `Play`, `Resume`, `/^Play /i`)
- **AND** clicks it
- **AND** waits up to 2000ms for the playback state to become `playing` or `loading`
- **AND** responds with the canonical playback-state object reflecting the result

#### Scenario: Pause while playing
- **WHEN** playback state is `playing`
- **AND** a POST request is made to `/playback/pause`
- **THEN** the service clicks the pause control via the a11y tree
- **AND** responds with a playback-state object whose `state` is `paused`

#### Scenario: Stop on on-demand content
- **WHEN** playback state is `playing` or `paused` on an on-demand BBC Sounds page
- **AND** a POST request is made to `/playback/stop`
- **THEN** the service pauses the media AND seeks the media element's `currentTime` to 0
- **AND** responds with a playback-state object whose `state` is `stopped`

#### Scenario: Stop on a live stream
- **WHEN** playback state is `playing` on a BBC Sounds live page
- **AND** no dedicated stop control is present
- **AND** a POST request is made to `/playback/stop`
- **THEN** the service pauses the media (live streams cannot be seeked to 0 meaningfully)
- **AND** responds with a playback-state object whose `state` is `stopped`

#### Scenario: Stop when already paused
- **WHEN** playback state is `paused` or `stopped`
- **AND** a POST request is made to `/playback/stop`
- **THEN** the service does NOT attempt to click a pause control (BBC relabels the button to "Play" when paused)
- **AND** for on-demand content, seeks the media element's `currentTime` to 0
- **AND** responds with HTTP 200 and a playback-state object whose `state` is `stopped`

#### Scenario: Play on a page with no playback surface
- **WHEN** the browser is on a page that has no matching play control (e.g., a blank page or a page with no BBC media player)
- **AND** a POST request is made to `/playback/play`
- **THEN** the service responds with HTTP 404 and an error naming the capability (`playback control not found`)
- **AND** no page interaction occurs
- **AND** this is the expected behavior even if no media element is yet in the DOM — BBC Sounds instantiates the media element when play is clicked, so play does NOT require a pre-existing media element

#### Scenario: Pause or stop when no media element is present
- **WHEN** the browser is on a page that has no `<audio>` or `<video>` element (including shadow DOM)
- **AND** a POST request is made to `/playback/pause` or `/playback/stop`
- **THEN** the service responds with HTTP 409 and an error describing that no media element is present
- **AND** no page interaction occurs

#### Scenario: Playback control not found on a page expected to have one
- **WHEN** a BBC Sounds page is loaded but no element matches any accepted play/pause accessible-name pattern
- **AND** a POST request is made to `/playback/play`
- **THEN** the service responds with HTTP 404 and an error naming the capability (`playback control not found`)
- **AND** logs the page URL and a snapshot of the media region for diagnosis

### Requirement: Canonical playback-state shape
The service SHALL expose a single canonical representation of media playback state, derived from the page's actual `HTMLMediaElement`, usable both standalone and as part of broader status reporting.

#### Scenario: Query playback state while playing
- **WHEN** a GET request is made to `/playback/state`
- **AND** a BBC Sounds page is loaded with media playing
- **THEN** the response includes `state: "playing"` plus `mediaTime` (seconds), `duration` (seconds or null for live), and `source` (the current media element `currentSrc`)

#### Scenario: State shape enumerates six values
- **WHEN** a GET request is made to `/playback/state` under any browser condition
- **THEN** the `state` field is always one of: `playing`, `paused`, `stopped`, `loading`, `error`, `idle`
- **AND** `idle` is reported when no BBC Sounds page with a media element is loaded
- **AND** `loading` is reported when the media element's `readyState` is below `HAVE_CURRENT_DATA` (regardless of the `paused` flag — the post-click transient is paused=true while BBC's player wires up the stream, and must not read as `stopped`)
- **AND** `error` is reported when the media element's `error` property is set, together with `error.code` and `error.message`
- **AND** `stopped` is reported when the media element is paused AND either `currentTime === 0` (on-demand at start) OR the duration is non-finite (live stream — live pause is functionally stop because resuming re-snaps to the live edge)

#### Scenario: State derivation uses the shadow-DOM media element
- **WHEN** the service derives playback state
- **THEN** it walks shadow roots of the current page to locate the first `<audio>` or `<video>` element
- **AND** extracts `readyState`, `paused`, `currentTime`, `duration`, `error`, and `currentSrc` in a single page evaluation
- **AND** maps those fields to the canonical state value deterministically

#### Scenario: Derivation is the only place that reads media-element DOM state
- **WHEN** a developer or caller needs playback state
- **THEN** they obtain it via `/playback/state` or the `playback` field on `/status`
- **AND** do not need to write custom `/evaluate` scripts to inspect the media element

### Requirement: Status endpoint includes playback
The `/status` endpoint SHALL include the canonical playback-state object so a single call can report service, browser, and playback health together.

#### Scenario: Status with active playback
- **WHEN** a GET request is made to `/status`
- **AND** a BBC Sounds page is loaded with media playing
- **THEN** the response includes a `playback` field equal to the object that `/playback/state` would return for the same page
- **AND** existing `/status` fields (service health, page, browser binary metadata) are unchanged

#### Scenario: Status when no media is present
- **WHEN** a GET request is made to `/status`
- **AND** the browser is on a page with no media element (e.g., the BBC Sounds home page)
- **THEN** the `playback` field is present with `state: "idle"`

### Requirement: Playback is controlled exclusively through `/playback/*`
Callers SHALL use the `/playback/*` verbs to start, pause, or stop BBC Sounds playback, and SHALL NOT drive playback by posting to `/action` with BBC play/pause accessible names. The generic `/action` endpoint remains available for non-playback interactions (e.g., clicking a search-result card), but is not the contract for playback.

#### Scenario: Playback via the dedicated verbs
- **WHEN** a caller needs to start, pause, or stop playback on a BBC Sounds page
- **THEN** it posts to `/playback/play`, `/playback/pause`, or `/playback/stop`
- **AND** receives a canonical playback-state object in the response

#### Scenario: `/action` is used for non-playback clicks
- **WHEN** a caller needs to click an element that is not a media play/pause/stop control (for example, a search-result link)
- **THEN** it posts to `/action` with the element's ARIA role and name
- **AND** the service behaves as described in the "Perform an action by ARIA role and name" requirement
