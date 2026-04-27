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

### Requirement: Report service infrastructure health
The service SHALL expose an HTTP endpoint that reports VPN and browser process readiness.

#### Scenario: Service is healthy with VPN connected
- **WHEN** a GET request is made to `/health`
- **AND** the VM has an active VPN connection to a UK server
- **AND** the browser process is running
- **THEN** the response includes `{ "vpn": { "connected": true, "detected_country": "GB", "last_check": "2026-04-19T10:30:00Z" }, "browser": { "running": true } }`
- **AND** the HTTP status is 200

#### Scenario: Service is healthy but VPN is disconnected
- **WHEN** a GET request is made to `/health`
- **AND** the VM does not have an active VPN connection
- **AND** the browser process is still running
- **THEN** the response includes `{ "vpn": { "connected": false, "detected_country": null, "last_check": "2026-04-19T10:30:00Z" }, "browser": { "running": true } }`
- **AND** the HTTP status is 200

#### Scenario: Service is unhealthy with browser crashed
- **WHEN** a GET request is made to `/health`
- **AND** the browser process has exited unexpectedly
- **THEN** the response includes `{ "vpn": { ... }, "browser": { "running": false, "reason": "<diagnostic message>" } }`
- **AND** the HTTP status is 200 (health check itself succeeds; the infrastructure condition is the payload)

#### Scenario: VPN status check is cached with timestamp
- **WHEN** a GET request is made to `/health`
- **THEN** the response includes a `vpn.last_check` timestamp
- **AND** the timestamp reflects when VPN status was last verified (may be up to 10 seconds old due to caching)
- **AND** callers can use this timestamp to decide whether to re-check or fall back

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

#### Scenario: Status when browser is unavailable
- **WHEN** a GET request is made to `/status`
- **AND** the browser process is crashed or not yet initialized
- **THEN** the HTTP status is 503
- **AND** the response body contains an `error` field describing the browser unavailability
- **AND** callers are expected to consult `/health` for the infrastructure condition

#### Scenario: Status when playback probe fails
- **WHEN** a GET request is made to `/status`
- **AND** the browser is up but the playback-state probe throws
- **THEN** the response includes `{ "playback": { "state": "error", "error": "<message>" } }`
- **AND** the HTTP status is 200 (the endpoint does NOT silently report `idle` when the probe actually failed)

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

### Requirement: Chromium runs in a Podman container joined to the `bbc` network namespace
The Chromium browser process driving Tier 3 SHALL run inside a Podman container that we build and deploy. The container SHALL join the `bbc` network namespace via Podman's `--network=container:gluetun` flag, sharing Gluetun's network stack. Chromium SHALL have no LAN reachability and SHALL egress only via the Gluetun-terminated NordVPN UK tunnel. The Fastify HTTP server SHALL continue to run in root netns and continue to bind its existing LAN port; the laptop orchestrator's view of vm-service SHALL be unchanged.

#### Scenario: Chromium container is joined to Gluetun's netns
- **WHEN** the Chromium container is running on the guest
- **AND** an operator runs `podman inspect radiobox-bbc-chromium --format '{{.HostConfig.NetworkMode}}'`
- **THEN** the reported value indicates the container shares the Gluetun container's network namespace (e.g. `container:gluetun` or `container:<gluetun-container-id>`)

#### Scenario: Chromium shares the `bbc` namespace inode
- **WHEN** the Chromium container is running on the guest
- **AND** an operator compares the network-namespace inode for `radiobox-bbc-chromium`, `gluetun`, and `/var/run/netns/bbc`
- **THEN** all three inode values match

#### Scenario: Fastify is reachable on the LAN at the existing port
- **WHEN** Fastify is running on the guest
- **AND** the laptop makes an HTTP GET to `/health` against the guest's existing LAN endpoint
- **THEN** the request succeeds with the expected response shape
- **AND** no operator-side configuration change relative to slice 2 was required

#### Scenario: Chromium has no LAN reachability
- **WHEN** the Chromium container attempts to reach an address on the host's LAN (e.g. via a navigation triggered through CDP)
- **THEN** the request fails (no route from `bbc` to LAN)

### Requirement: Manage browser lifecycle
The service SHALL manage a single persistent Chromium instance running in a Podman container joined to the `bbc` network namespace, connected to from the root-netns Fastify process via CDP. The Chromium container and Fastify SHALL run as independent systemd units; Chromium SHALL NOT be a process-tree child of Fastify.

#### Scenario: Fastify connects to a pre-existing Chromium at startup
- **WHEN** the vm-service Fastify unit starts
- **AND** the Chromium container is already active and CDP is reachable at `http://127.0.0.1:9222`
- **THEN** Fastify connects to the running Chromium via Playwright's `chromium.connectOverCDP(...)` and is ready to accept commands
- **AND** Fastify does NOT launch a Chromium child process

#### Scenario: Fastify retries CDP connection while Chromium is still booting
- **WHEN** the Fastify unit starts
- **AND** the Chromium container is starting but CDP is not yet bound
- **THEN** Fastify retries the CDP connection internally with bounded back-off totalling at most 30 seconds
- **AND** succeeds without exiting if Chromium becomes reachable within that window

#### Scenario: CDP disconnect causes Fastify to exit and be restarted by systemd
- **WHEN** the CDP connection between Fastify and Chromium is lost (e.g. Chromium container restarts, Gluetun cycle cascades a SIGTERM)
- **THEN** Fastify exits non-zero
- **AND** systemd restarts the Fastify unit per its restart policy without permanently parking it as `failed` under realistic Gluetun cycle rates

#### Scenario: Fastify restart leaves Chromium running
- **WHEN** an operator runs `sudo systemctl restart vm-service`
- **THEN** the Chromium container continues running uninterrupted
- **AND** the new Fastify instance reconnects to the existing Chromium browser context

### Requirement: VPN dependency
All browser requests to BBC Sounds domains SHALL egress via the Gluetun-terminated NordVPN UK tunnel that owns the `bbc` network namespace. Chromium SHALL have no network reachability to the host's LAN; if the Gluetun tunnel is down, Chromium SHALL fail closed (no fall-back to direct or non-VPN egress).

#### Scenario: Chromium egress is UK-routed
- **WHEN** the Chromium container is running and navigates to a geo-detection endpoint
- **THEN** the observed source IP geolocates to the UK
- **AND** the egress goes via Gluetun's WireGuard tunnel, not via any root-netns interface

#### Scenario: Gluetun is down — browser requests fail closed
- **WHEN** the Gluetun container is stopped
- **THEN** the BindsTo cascade also stops the Chromium container
- **AND** subsequent vm-service requests targeting Chromium fail with a clear error
- **AND** no browser request leaks to direct (non-VPN) egress

### Requirement: Orchestrator validates infrastructure health before browser automation
The orchestrator SHALL check infrastructure health (VPN and browser readiness) via `/health` before delegating Tier 3 browser automation requests to the VM service.

#### Scenario: Infrastructure is healthy, browser automation proceeds
- **WHEN** the orchestrator receives a request for Tier 3 content (browser automation required)
- **AND** makes a GET request to `/health`
- **AND** receives `{ "vpn": { "connected": true, "detected_country": "GB" }, "browser": { "running": true } }`
- **THEN** the orchestrator delegates the browser automation task to the VM service (e.g., POST to `/navigate`, `/action`, `/playback/play`)
- **AND** the VM service processes the request assuming BBC Sounds is geographically accessible

#### Scenario: VPN is not available, browser automation is skipped
- **WHEN** the orchestrator receives a Tier 3 request
- **AND** makes a GET request to `/health`
- **AND** receives `{ "vpn": { "connected": false }, "browser": { "running": true } }`
- **THEN** the orchestrator does NOT delegate the browser task
- **AND** falls back to Tier 1 or Tier 2 if available
- **AND** optionally notifies the user that playback requires geographic access (VPN)

#### Scenario: Browser is not running, browser automation is skipped
- **WHEN** the orchestrator receives a Tier 3 request
- **AND** makes a GET request to `/health`
- **AND** receives `{ "vpn": { "connected": true }, "browser": { "running": false } }`
- **THEN** the orchestrator does NOT delegate the browser task
- **AND** falls back to Tier 1 if available

#### Scenario: Health check fails, browser automation is blocked
- **WHEN** the orchestrator makes a GET request to `/health`
- **AND** the request times out or returns a non-2xx status
- **THEN** the orchestrator treats both VPN and browser as unavailable for that request
- **AND** does not delegate browser automation tasks
- **AND** falls back to lower tiers

### Requirement: Chromium runtime unit is sourced from a Quadlet `.container` file

The systemd unit that runs the Chromium-in-`bbc` container SHALL have its source-of-truth as `/etc/containers/systemd/radiobox-bbc-chromium.container`. The Quadlet source SHALL generate the existing `radiobox-bbc-chromium.service` unit (same name as in slice 3 so all existing references continue to resolve). The Quadlet source SHALL declare `Network=container:radiobox-gluetun` (the Quadlet equivalent of `--network=container:gluetun`) so the container joins Gluetun's `bbc` network namespace.

#### Scenario: Quadlet source is present and references Gluetun by container name

- **WHEN** `deploy/satellite/setup.sh` has run successfully on the guest
- **THEN** `/etc/containers/systemd/radiobox-bbc-chromium.container` exists
- **AND** the file contains `Network=container:radiobox-gluetun` (or the canonical Quadlet form for joining the Gluetun container's netns)
- **AND** `systemctl cat radiobox-bbc-chromium.service` reports the unit was generated from that Quadlet source

#### Scenario: Generated unit preserves the slice-3 lifecycle semantics

- **WHEN** the generated `radiobox-bbc-chromium.service` is inspected
- **THEN** it carries (via Quadlet directives translating to `[Unit]`/`[Service]`) the equivalent of `BindsTo=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, `Restart=on-failure`
- **AND** it carries an `ExecStartPre=` (or Quadlet-equivalent) that force-removes any prior container with the same name before starting
- **AND** the Gluetun-cycle behaviour described in the slice-3 "Browser process survives Gluetun cycles" requirement is preserved bit-for-bit

#### Scenario: Hand-written legacy `radiobox-bbc-chromium.service` is removed

- **WHEN** `deploy/satellite/setup.sh` has run on a guest where the legacy `/etc/systemd/system/radiobox-bbc-chromium.service` previously existed
- **THEN** the legacy file no longer exists at that path
- **AND** the only unit source for Chromium is the Quadlet `.container` file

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

### Requirement: Browser runtime is a pinned container image, not a host binary
The Chromium runtime SHALL be supplied by a Podman container image built from this repository (`debian:trixie-slim` base + `apt install --no-install-recommends chromium xvfb socat ca-certificates`). The image SHALL be tagged deterministically (e.g. with a build date or content identifier) and the Chromium systemd unit SHALL reference that exact tag. The image SHALL include the in-container relay process that exposes CDP on `0.0.0.0:9222` inside `bbc` even if Chromium itself remains bound to loopback on `127.0.0.1:9223`. The service SHALL NOT use any other Chromium source: not Playwright's bundled binaries, not the host's `/usr/bin/chromium`, not Snap, not a pulled upstream image.

#### Scenario: Image is built and loaded on the guest
- **WHEN** the deploy/build pipeline runs
- **THEN** a `Containerfile` in this repository is built into an image tagged `localhost/radiobox-bbc-chromium:<deterministic-tag>`
- **AND** the image is loaded onto the guest via `podman save | ssh ... podman load` or an equivalent reproducible path
- **AND** the Chromium systemd unit's `podman run` references that exact tag (no `:latest`)

#### Scenario: Image binary is a real `/usr/bin/chromium`
- **WHEN** the Chromium container is running
- **AND** an operator runs `podman exec radiobox-bbc-chromium readlink -f /usr/bin/chromium`
- **THEN** the path resolves to a real Chromium executable inside the container (not a Snap shim, not a Playwright path)

#### Scenario: Image build does not invoke `playwright install chromium`
- **WHEN** the `Containerfile` and any helper scripts are inspected
- **THEN** they do not invoke `playwright install chromium` or any Playwright-bundled binary path
- **AND** the resulting image does not contain `~/.cache/ms-playwright/`

#### Scenario: Container fails to start on missing image
- **WHEN** the Chromium systemd unit starts
- **AND** the referenced image tag is not present in the local Podman image store
- **THEN** the unit logs a clear error naming the missing image tag
- **AND** exits with a non-zero status before binding the CDP port
- **AND** the Fastify unit's CDP retry loop fails fast and exits non-zero before binding port 3000

### Requirement: Restarts are deterministic and leave no orphan processes
Both the Fastify (root) and Chromium (container) systemd units SHALL guarantee that a restart of either unit leaves no stale processes from the prior instance holding the ports they bind. The Fastify unit owns port 3000 in root; the Chromium container owns port 9222 inside `bbc` (exposed to root via Gluetun's port-map). Each unit's `ExecStartPre=` SHALL clean up its own prior state before starting (`podman rm -f <name>` for the container; orphan-port termination for Fastify).

#### Scenario: Fastify restart after a clean stop
- **WHEN** an operator runs `sudo systemctl restart vm-service`
- **THEN** all child processes of the prior Fastify instance are terminated before the new instance starts
- **AND** the new instance binds port 3000 in root on the first attempt
- **AND** the Chromium container is unaffected

#### Scenario: Chromium container restart after a clean stop
- **WHEN** an operator runs `sudo systemctl restart radiobox-bbc-chromium`
- **THEN** any prior container with the same name is removed by `ExecStartPre=-/usr/bin/podman rm -f`
- **AND** the new container exposes CDP on port 9222 inside `bbc` on the first attempt
- **AND** Gluetun is unaffected

#### Scenario: Restart with pre-existing orphan Fastify process
- **WHEN** an operator runs `sudo systemctl restart vm-service`
- **AND** a stale `node index.js` process (started outside the systemd unit) is already holding port 3000
- **THEN** the systemd `ExecStartPre` cleanup terminates the orphan
- **AND** the new instance binds the port cleanly

#### Scenario: Deploy script never starts the service outside systemd
- **WHEN** `deploy/vm/deploy_vm.py` pushes a new build to the VM
- **THEN** it restarts the service only via `sudo systemctl restart vm-service`
- **AND** it does not fall back to a `nohup`-spawned `node index.js` that would escape the unit's control group

### Requirement: Runtime binary metadata is visible via /status
The `/status` endpoint SHALL include the path and version string of the currently connected browser binary so that operators can verify the runtime from outside the VM. The metadata SHALL reflect the binary running inside the Chromium container, obtained via the CDP `Browser.getVersion` call against the connected Chromium.

#### Scenario: Browser binary metadata is reported
- **WHEN** a GET request is made to `/status`
- **AND** Fastify is connected to Chromium via CDP
- **THEN** the response includes `browser.binary.path` (the in-container path, typically `/usr/bin/chromium`)
- **AND** the response includes `browser.binary.version` (e.g., `"Chromium 130.0.6723.116"`) obtained from CDP `Browser.getVersion`

#### Scenario: Codec probe on connect logs a warning if AAC support regresses
- **WHEN** Fastify connects to Chromium via CDP
- **AND** `HTMLMediaElement.canPlayType('audio/mp4; codecs="mp4a.40.2"')` evaluated in a fresh page returns anything other than `"probably"`
- **THEN** Fastify logs a warning that the runtime's AAC support has regressed, including the canPlayType result
- **AND** Fastify continues to operate (does not exit)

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

### Requirement: Resolve on-demand programme metadata for orchestrator playback
The service SHALL expose an on-demand resolver contract that returns machine-usable programme metadata (including mandatory VPID) for orchestrator Tier 3 delegation.

#### Scenario: Resolve query to programme metadata
- **WHEN** a GET request is made to `/resolve/on-demand?query=desert%20island%20discs`
- **THEN** the service performs browser-assisted lookup on BBC Sounds
- **AND** returns a JSON payload containing resolved programme metadata including title, programme ID, and explicit VPID required for subsequent media resolution

#### Scenario: Resolve query with no matching programme
- **WHEN** a GET request is made to `/resolve/on-demand` with a query that yields no matches
- **THEN** the service returns a not-found response with a descriptive reason
- **AND** does not return guessed or partial identifiers

#### Scenario: Resolve fails due to browser/VPN unavailability
- **WHEN** a GET request is made to `/resolve/on-demand`
- **AND** the browser session is unavailable or VPN preconditions for BBC access are not met
- **THEN** the service returns an error response that distinguishes infrastructure unavailability from content-not-found
- **AND** includes diagnostics suitable for orchestrator fallback decisions

