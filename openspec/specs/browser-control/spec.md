# browser-control

## Purpose
Describe the browser-control capability for driving BBC Sounds playback through accessibility-first browser automation.

## Requirements

### Requirement: Navigate to a URL
The service SHALL accept a URL and navigate the browser to it.

#### Scenario: Navigate to a valid BBC Sounds URL
- **WHEN** a POST request is made to `/navigate` with `{ "url": "https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm" }`
- **THEN** the browser navigates to that URL
- **AND** the response includes the page title and final URL (after any redirects)

#### Scenario: Navigate to an invalid URL
- **WHEN** a POST request is made to `/navigate` with a malformed or unreachable URL
- **THEN** the service returns an error response with a descriptive message
- **AND** the browser remains on its previous page

### Requirement: Snapshot the accessibility tree
The service SHALL return an accessibility tree snapshot of a page region as YAML.

#### Scenario: Snapshot a specific region by selector
- **WHEN** a POST request is made to `/snapshot` with `{ "selector": "main" }`
- **THEN** the service returns the ARIA snapshot (YAML) of the element matching that selector
- **AND** the response is compact enough to pass to an LLM for interpretation

#### Scenario: Snapshot the full page
- **WHEN** a POST request is made to `/snapshot` with no selector or `{ "selector": "body" }`
- **THEN** the service returns the ARIA snapshot of the full page body

#### Scenario: Snapshot with invalid selector
- **WHEN** a POST request is made to `/snapshot` with a selector that matches no element
- **THEN** the service returns an error response indicating the element was not found

### Requirement: Perform an action by ARIA role and name
The service SHALL interact with page elements using accessibility tree locators.

#### Scenario: Click a button by role and name
- **WHEN** a POST request is made to `/action` with `{ "role": "button", "name": "Play" }`
- **THEN** the service clicks the element matching that ARIA role and accessible name
- **AND** the response confirms the action was performed

#### Scenario: Action with partial name match
- **WHEN** a POST request is made to `/action` with `{ "role": "button", "name": "Play.*Radio 4" }`
- **THEN** the service treats the name as a regular expression and clicks the first matching element

#### Scenario: Action targeting a non-existent element
- **WHEN** a POST request is made to `/action` with a role/name combination that matches no element
- **THEN** the service returns an error response indicating the element was not found
- **AND** no page interaction occurs

### Requirement: Search BBC Sounds
The service SHALL navigate to BBC Sounds search and return results as an a11y tree snapshot.

#### Scenario: Search by query string
- **WHEN** a POST request is made to `/search` with `{ "query": "desert island discs" }`
- **THEN** the service navigates to the BBC Sounds search page with the query
- **AND** waits for results to load
- **AND** returns the a11y tree snapshot of the search results region

### Requirement: Report service and playback status
The service SHALL report its health and the current browser state.

#### Scenario: Service is healthy with active playback
- **WHEN** a GET request is made to `/status`
- **AND** the browser is running with a BBC Sounds page loaded
- **THEN** the response includes: service health (ok), current page URL, page title, and browser process status

#### Scenario: Service is healthy but browser has crashed
- **WHEN** a GET request is made to `/status`
- **AND** the browser process has exited unexpectedly
- **THEN** the response indicates the browser is down
- **AND** includes the reason if available

### Requirement: Evaluate arbitrary JavaScript
The service SHALL provide an escape hatch for running JavaScript in the page context.

#### Scenario: Execute a script that returns a value
- **WHEN** a POST request is made to `/evaluate` with `{ "script": "document.title" }`
- **THEN** the service evaluates the script in the browser page context
- **AND** returns the result as JSON

#### Scenario: Execute a script that throws
- **WHEN** a POST request is made to `/evaluate` with a script that throws an error
- **THEN** the service returns an error response with the exception message

### Requirement: Authenticate with BBC ID
The service SHALL handle BBC ID login and maintain an authenticated session.

#### Scenario: Initial login with valid credentials
- **WHEN** `BBC_ID_EMAIL` and `BBC_ID_PASSWORD` environment variables are set
- **AND** no saved storage state exists
- **AND** a POST request is made to `/login`
- **THEN** the service navigates to the BBC ID sign-in page
- **AND** enters the credentials using a11y tree locators
- **AND** completes the sign-in flow
- **AND** saves the storage state (cookies + local storage) to disk
- **AND** returns a success response

#### Scenario: Restore session from saved storage state
- **WHEN** the service starts
- **AND** a saved storage state file exists on disk
- **THEN** the browser context loads the saved storage state
- **AND** the session is authenticated without requiring a fresh login

#### Scenario: Session expired, automatic re-authentication
- **WHEN** the browser navigates to a BBC Sounds page
- **AND** the page redirects to a BBC ID login page (session expired)
- **THEN** the service detects the login redirect
- **AND** re-authenticates using the stored credentials
- **AND** saves the updated storage state to disk
- **AND** retries the original navigation

#### Scenario: Login with invalid credentials
- **WHEN** a POST request is made to `/login`
- **AND** the credentials are invalid
- **THEN** the service returns an error response indicating authentication failed
- **AND** no storage state is saved

#### Scenario: Credentials not configured
- **WHEN** `BBC_ID_EMAIL` or `BBC_ID_PASSWORD` environment variables are not set
- **AND** no saved storage state exists
- **THEN** the service starts without authentication
- **AND** the `/status` endpoint reports the session as unauthenticated
- **AND** requests to authenticated content will see the BBC's unauthenticated experience

### Requirement: Manage browser lifecycle
The service SHALL manage a single persistent Chromium instance.

#### Scenario: Browser launches at service startup
- **WHEN** the service starts
- **THEN** it launches a headless Chromium instance via Playwright
- **AND** the browser is ready to accept commands
- **AND** CDP is available on port 9222 for development access

#### Scenario: Browser crash recovery
- **WHEN** the Chromium process exits unexpectedly
- **AND** a subsequent request arrives
- **THEN** the service attempts to relaunch the browser
- **AND** returns an error if relaunch fails

### Requirement: VPN dependency
All browser requests to BBC Sounds domains SHALL route through the VM's WireGuard VPN tunnel.

#### Scenario: VPN is active
- **WHEN** the VPN tunnel is up
- **AND** the browser navigates to BBC Sounds
- **THEN** content loads successfully with UK geo-restriction satisfied

#### Scenario: VPN is down
- **WHEN** the VPN tunnel is not active
- **AND** the browser navigates to BBC Sounds
- **THEN** the BBC may return geo-blocked content or errors
- **AND** the `/status` endpoint SHOULD report VPN connectivity status if detectable

### Requirement: Browser runtime diagnostics are evidence-based
The browser-control capability SHALL support Phase 2 diagnostics that confirm the VM browser runtime's codec support via live probes, not repo-level assumptions alone.

#### Scenario: Diagnose codec support in the deployed runtime
- **WHEN** a developer runs codec-capability checks through the VM service `/evaluate` endpoint
- **THEN** they can collect evidence including: browser identity (UA string), `canPlayType` results for AAC/HLS, `mediaCapabilities.decodingInfo` output, and observed BBC live page media-element state
- **AND** the evidence is gathered from the actual deployed VM browser process, not from configuration review alone

#### Scenario: Diagnose BBC live playback behavior
- **WHEN** a developer navigates to a BBC Sounds live page via `/navigate` and evaluates the shadow-DOM media element
- **THEN** they can observe `readyState`, `networkState`, `error`, and source URL
- **AND** determine whether playback failure is caused by a codec limitation vs. a geo-block, DRM, or network issue

### Requirement: Supported Tier 3 browser runtime is explicit and codec-capable
The browser-control capability SHALL declare the VM browser runtime used for Tier 3 playback by package and binary path, and that runtime SHALL decode BBC HLS streams (AAC-LC and H.264) with a non-automation browser fingerprint.

#### Scenario: Runtime decision is captured for follow-on changes
- **WHEN** the browser-runtime spike completes
- **THEN** `deploy/vm/VM-REQUIREMENTS.md` names the supported runtime as Debian's `chromium` package at `/usr/bin/chromium` on the VM (Debian 13 trixie, aarch64), with install recipe and rationale
- **AND** the runtime's `HTMLMediaElement.canPlayType` reports at least `"probably"` for `audio/mp4; codecs="mp4a.40.2"` and `video/mp4; codecs="avc1.42E01E"`
- **AND** the runtime reports a Chrome-family UA without `HeadlessChrome` and `navigator.webdriver === false`
- **AND** later implementation changes can rely on that runtime as fixed without reopening the codec question

### Requirement: Browser binary is deterministic and fail-fast
The service SHALL launch the system Chromium at `/usr/bin/chromium` and SHALL NOT fall back to any other browser binary (including Playwright's bundled `chromium` or `headless_shell`). If the configured binary is missing or not executable at service startup, the service SHALL exit non-zero before binding its HTTP port.

#### Scenario: System Chromium is present and executable
- **WHEN** the service starts
- **AND** `/usr/bin/chromium` exists and is executable
- **THEN** the service launches Chromium from that path
- **AND** no Playwright-bundled Chromium binary is spawned in the process tree

#### Scenario: System Chromium is missing
- **WHEN** the service starts
- **AND** `/usr/bin/chromium` does not exist (or is not executable)
- **THEN** the service logs a clear error naming the missing binary path
- **AND** exits with a non-zero status before binding port 3000
- **AND** does not attempt to fall back to Playwright's bundled Chromium

#### Scenario: No bundled Chromium on disk
- **WHEN** the vm-service deploy/install scripts run
- **THEN** they do not invoke `playwright install chromium`
- **AND** the VM does not contain a Playwright-managed Chromium build under `~/.cache/ms-playwright/`

### Requirement: Restarts are deterministic and leave no orphan processes
The service lifecycle SHALL guarantee that a restart of the vm-service unit leaves no stale `node`, `chromium`, `xvfb-run`, `Xvfb`, or Playwright `headless_shell` processes holding ports 3000 or 9222.

#### Scenario: Restart after a clean stop
- **WHEN** an operator runs `sudo systemctl restart vm-service` while the service is running normally
- **THEN** all child processes of the prior instance are terminated before the new instance starts
- **AND** the new instance successfully binds ports 3000 and 9222 on the first attempt

#### Scenario: Restart with pre-existing orphan processes
- **WHEN** an operator runs `sudo systemctl restart vm-service`
- **AND** a stale `node index.js` or `chromium` or `headless_shell` process (started outside the systemd unit) is already holding port 3000 or 9222
- **THEN** the systemd `ExecStartPre` cleanup terminates those orphans
- **AND** the new instance binds the ports cleanly
- **AND** all HTTP requests after restart are served by the new process (not the orphan)

#### Scenario: Deploy script never starts the service outside systemd
- **WHEN** `deploy/vm/deploy.sh` pushes a new build to the VM
- **THEN** it restarts the service only via `sudo systemctl restart vm-service`
- **AND** it does not fall back to a `nohup`-spawned `node index.js` that would escape the unit's control group

### Requirement: Runtime binary metadata is visible via /status
The `/status` endpoint SHALL include the path and version string of the currently running browser binary so that operators can verify the runtime from outside the VM.

#### Scenario: Browser binary metadata is reported
- **WHEN** a GET request is made to `/status`
- **AND** the browser is running
- **THEN** the response includes `browser.binary.path` set to `/usr/bin/chromium`
- **AND** the response includes `browser.binary.version` (e.g., `"Chromium 147.0.7727.55"`) captured from `/usr/bin/chromium --version` at launch time

#### Scenario: Codec probe on startup logs a warning if AAC support regresses
- **WHEN** the service launches Chromium
- **AND** `HTMLMediaElement.canPlayType('audio/mp4; codecs="mp4a.40.2"')` returns anything other than `"probably"`
- **THEN** the service logs a warning that the runtime's AAC support has regressed, including the canPlayType result
- **AND** the service continues to start (does not exit)
