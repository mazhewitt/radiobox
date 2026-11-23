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
- **AND** the previous page is not restored: an unreachable URL leaves the browser on Chromium's own error page, so the caller navigates again before using the page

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
- **AND** the timestamp reflects when VPN status was last verified; `/health` never waits for a probe, so once the cached result is older than its 10 second lifetime the handler starts a background refresh and answers with the cached value, and the timestamp can be older than 10 seconds (after an idle gap, or while a probe is in flight)
- **AND** callers can use this timestamp to decide whether to re-check or fall back

### Requirement: Report browser application state and playback
The service SHALL report the current browser authentication state, page context, and playback state via the `/status` endpoint. Infrastructure readiness (VPN, browser process) is reported separately via the `/health` endpoint.

#### Scenario: Status with authenticated session and active playback
- **WHEN** a GET request is made to `/status`
- **AND** the browser is authenticated with a valid BBC ID session
- **AND** the browser's current page is `https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm`
- **AND** the resolver's mpv player is playing BBC Radio 4 resolved through Tier 2
- **THEN** the response includes `{ "session": { "authenticated": true, "email": "user@example.com" }, "page": { "url": "https://www.bbc.co.uk/sounds/play/live:bbc_radio_fourfm", "title": "BBC Radio 4 FM" }, "playback": { "state": "playing", "mediaTime": 120.5, "duration": null, "source": "tier2" } }`
- **AND** `playback` is the resolver's mpv playback state (`source` is the tier label `tier1`, `tier2` or `tier3`, not a media URL), not a probe of the browser page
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

#### Scenario: Status reports mpv playback state without probing the page
- **WHEN** a GET request is made to `/status`
- **AND** the browser is up
- **THEN** the response's `playback` is a copy of the resolver's in-memory mpv playback state, the state machine behind `/play`, `/pause` and `/stop`
- **AND** `/status` does NOT probe the browser page or its media element for playback state
- **AND** an mpv error is reported as `{ "playback": { "state": "error", "error": { "code": <error-code>, "message": "..." } } }`, not as `idle`
- **AND** the HTTP status is 200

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
The Chromium browser process driving Tier 3 SHALL run inside a Podman container that we build and deploy. The container SHALL join the `bbc` network namespace via Podman's `--network=container:gluetun` flag, sharing Gluetun's network stack. Chromium SHALL have no LAN reachability and SHALL egress only via the Gluetun-terminated NordVPN UK tunnel. The resolver's HTTP server SHALL run inside the same `bbc` netns (also via `--network=container:gluetun`) and SHALL be exposed back into root via the Gluetun-managed port-map (`127.0.0.1:3000:3000`); the orchestrator's view of the resolver endpoint SHALL be reachable on root loopback at port 3000 without any operator-side change.

#### Scenario: Chromium container is joined to Gluetun's netns
- **WHEN** the Chromium container is running on the guest
- **AND** an operator runs `podman inspect radiobox-bbc-chromium --format '{{.HostConfig.NetworkMode}}'`
- **THEN** the reported value indicates the container shares the Gluetun container's network namespace (e.g. `container:gluetun` or `container:<gluetun-container-id>`)

#### Scenario: Chromium and resolver share the `bbc` namespace inode
- **WHEN** the Chromium container and resolver container are running on the guest
- **AND** an operator compares the network-namespace inode for `radiobox-bbc-chromium`, `radiobox-resolver`, `gluetun`, and `/var/run/netns/bbc`
- **THEN** all four inode values match

#### Scenario: Resolver HTTP listener is reachable on root loopback at port 3000
- **WHEN** the resolver is running on the guest
- **AND** the orchestrator (running with `Network=host` in root netns) makes an HTTP GET to `http://127.0.0.1:3000/health`
- **THEN** the request succeeds via the Gluetun-managed port-map
- **AND** no operator-side configuration change relative to slice 5 is required

#### Scenario: Chromium has no LAN reachability
- **WHEN** the Chromium container attempts to reach an address on the host's LAN (e.g. via a navigation triggered through CDP)
- **THEN** the request fails (no route from `bbc` to LAN)

### Requirement: Manage browser lifecycle
The resolver SHALL manage a single persistent Chromium instance running in a Podman container joined to the `bbc` network namespace, connected to from the resolver's Fastify process via CDP. The Chromium container and the resolver container SHALL run as independent systemd units; Chromium SHALL NOT be a process-tree child of the resolver. Both share the `bbc` netns, so the CDP target stays at `http://127.0.0.1:9222` from inside the resolver container.

#### Scenario: Resolver connects to a pre-existing Chromium at startup
- **WHEN** the resolver service starts
- **AND** the Chromium container is already active and CDP is reachable at `http://127.0.0.1:9222` inside `bbc`
- **THEN** the resolver connects to the running Chromium via Playwright's `chromium.connectOverCDP(...)` and is ready to accept commands
- **AND** the resolver does NOT launch a Chromium child process

#### Scenario: Resolver retries CDP connection while Chromium is still booting
- **WHEN** the resolver starts
- **AND** the Chromium container is starting but CDP is not yet bound
- **THEN** the resolver retries the CDP connection internally with bounded exponential back-off of about 30 seconds (default delays 0.5 s, 1 s, 2 s, 4 s, 8 s, 16 s between attempts, overridable via `CDP_RETRY_DELAYS_MS`)
- **AND** succeeds without exiting if Chromium becomes reachable within that window

#### Scenario: CDP disconnect causes the resolver to recover in-process
- **WHEN** the CDP connection between the resolver and Chromium is lost (e.g. Chromium container restarts, Gluetun cycle cascades a SIGTERM)
- **THEN** the resolver's in-process CDP recovery (the slice-4 `scheduleBrowserRecovery()` mechanism) reconnects without exiting the resolver process
- **AND** subsequent Tier 3 calls succeed once the new Chromium is reachable

#### Scenario: Resolver restart leaves Chromium running
- **WHEN** an operator runs `sudo systemctl restart radiobox-resolver.service`
- **THEN** the Chromium container continues running uninterrupted
- **AND** the new resolver instance reconnects over CDP to the still-running Chromium (without launching a Chromium process of its own)
- **AND** opens a fresh browser context loaded from the saved storage state, so the BBC ID session carries over

### Requirement: VPN dependency
All resolver requests to BBC Sounds domains, MediaSelector, and Tier 1 RSS endpoints SHALL egress via the Gluetun-terminated NordVPN UK tunnel that owns the `bbc` network namespace. The resolver SHALL have no network reachability to the host's LAN; if the Gluetun tunnel is down, the resolver SHALL fail closed (no fall-back to direct or non-VPN egress).

#### Scenario: Resolver egress is UK-routed
- **WHEN** the resolver container is running and makes a MediaSelector or BBC Sounds request
- **THEN** the observed source IP geolocates to the UK
- **AND** the egress goes via Gluetun's WireGuard tunnel, not via any root-netns interface

#### Scenario: Gluetun is down — resolver requests fail closed
- **WHEN** the Gluetun container is stopped
- **THEN** the BindsTo cascade also stops the resolver and Chromium containers
- **AND** subsequent orchestrator requests against the resolver fail with a clear error (the orchestrator-side `resolver_unreachable` error)
- **AND** no resolver request leaks to direct (non-VPN) egress

### Requirement: Orchestrator delegates all Tier 3 work to the resolver via `POST /resolve`
The orchestrator SHALL delegate Tier 3 browser automation entirely to the resolver via the `content-resolution-service` capability's canonical content surface (`POST /resolve/candidates`, `POST /resolve/chosen`, `POST /play`, `POST /play/chosen`), not the debug side door `POST /resolve`. The orchestrator SHALL NOT call `/navigate`, `/action`, `/snapshot`, `/playback/*`, `/resolve/on-demand`, or `/evaluate` directly. Those endpoints remain available on the resolver for resolver-internal use, debug tooling, and tests, but they are no longer the contract any external caller depends on.

#### Scenario: Orchestrator's Tier 3 entry is the resolver's canonical play surface
- **WHEN** the orchestrator receives an MCP tool call that requires Tier 3 (e.g. `play_audio`)
- **THEN** the orchestrator calls only the resolver's canonical content surface specified in `content-resolution-service` (`POST /resolve/candidates`, `POST /resolve/chosen`, `POST /play`, `POST /play/chosen`, and the playback transport endpoints), and does not post to the debug side door `POST /resolve`
- **AND** the orchestrator does NOT issue `/navigate`, `/action`, `/snapshot`, `/evaluate`, `/playback/play`, `/playback/pause`, `/playback/stop`, `/playback/state`, or `/resolve/on-demand`

#### Scenario: Resolver-internal use of the a11y-tree primitives is preserved
- **WHEN** the resolver's own Tier 3 implementation needs to navigate, snapshot, click, or query playback state to do its job
- **THEN** it MAY use the existing `/navigate`, `/action`, `/snapshot`, `/playback/*`, and `/evaluate` handlers via in-process function calls (no self-HTTP)
- **AND** those handlers SHALL continue to behave per the slice-3/4 specs for the primitives themselves

### Requirement: Chromium runtime unit is sourced from a Quadlet `.container` file

The systemd unit that runs the Chromium-in-`bbc` container SHALL have its source-of-truth as `/etc/containers/systemd/radiobox-bbc-chromium.container`. The Quadlet source SHALL generate the existing `radiobox-bbc-chromium.service` unit (same name as in slice 3 so all existing references continue to resolve). The Quadlet source SHALL declare `Network=container:radiobox-gluetun` (the Quadlet equivalent of `--network=container:gluetun`) so the container joins Gluetun's `bbc` network namespace.

#### Scenario: Quadlet source is present and references Gluetun by container name

- **WHEN** `ansible-playbook deploy/ansible/bootstrap.yml --limit <host>` has converged successfully on the guest
- **THEN** `/etc/containers/systemd/radiobox-bbc-chromium.container` exists
- **AND** the file contains `Network=container:radiobox-gluetun` (or the canonical Quadlet form for joining the Gluetun container's netns)
- **AND** `systemctl cat radiobox-bbc-chromium.service` reports the unit was generated from that Quadlet source

#### Scenario: Generated unit preserves the slice-3 lifecycle semantics

- **WHEN** the generated `radiobox-bbc-chromium.service` is inspected
- **THEN** it carries (via Quadlet directives translating to `[Unit]`/`[Service]`) the equivalent of `BindsTo=radiobox-gluetun.service`, `PartOf=radiobox-gluetun.service`, `After=radiobox-gluetun.service`, `Restart=on-failure`
- **AND** it carries an `ExecStartPre=` (or Quadlet-equivalent) that force-removes any prior container with the same name before starting
- **AND** the Gluetun-cycle behaviour described in the slice-3 "Browser process survives Gluetun cycles" requirement is preserved bit-for-bit

#### Scenario: Hand-written legacy `radiobox-bbc-chromium.service` is removed

- **WHEN** the canonical deployment automation (Ansible) runs on a guest
- **THEN** it installs no hand-written `/etc/systemd/system/radiobox-bbc-chromium.service`
- **AND** the only unit source for Chromium is the Quadlet `.container` file
- **AND** the one-time removal of a pre-Quadlet hand-written unit was a slice-4 cutover step and is no longer performed or verified by deployment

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
Both the resolver and Chromium (container) systemd units SHALL guarantee that a restart of either unit leaves no stale processes from the prior instance holding the ports they bind. The resolver container owns port 3000 inside `bbc`; the Chromium container owns port 9222 inside `bbc` (exposed to root via Gluetun's port-map). Each unit's `ExecStartPre=` SHALL clean up its own prior state before starting (`podman rm -f <name>` for the container; no host-side orphan-port termination is needed because the resolver runs only as a Quadlet container).

#### Scenario: Fastify restart after a clean stop
- **WHEN** an operator runs `sudo systemctl restart resolver`
- **THEN** all child processes of the prior Fastify instance are terminated before the new instance starts
- **AND** the new instance binds port 3000 in root on the first attempt
- **AND** the Chromium container is unaffected

#### Scenario: Chromium container restart after a clean stop
- **WHEN** an operator runs `sudo systemctl restart radiobox-bbc-chromium`
- **THEN** any prior container with the same name is removed by `ExecStartPre=-/usr/bin/podman rm -f`
- **AND** the new container exposes CDP on port 9222 inside `bbc` on the first attempt
- **AND** Gluetun is unaffected

#### Scenario: Restart with pre-existing orphan Fastify process
- **WHEN** an operator runs `sudo systemctl restart radiobox-resolver.service`
- **AND** a prior `radiobox-resolver` container from an earlier instance still exists
- **THEN** the Quadlet unit's `ExecStartPre=-/usr/bin/podman rm -f radiobox-resolver` removes it before the new container starts
- **AND** the new container binds port 3000 inside `bbc` cleanly
- **AND** the unit does no host-side orphan-port termination: the resolver runs only as the Quadlet container, so there is no host `node index.js` process to clean up (orphan listeners inside `bbc` are covered by resolver-packaging "Restart with a pre-existing orphan listener inside bbc")

#### Scenario: Deploy script never starts the service outside systemd
- **WHEN** the canonical deployment automation updates the resolver on the VM
- **THEN** it restarts the service only via the Quadlet-managed `radiobox-resolver.service`
- **AND** it does not fall back to a `nohup`-spawned `node index.js` that would escape the unit's control group

### Requirement: Runtime binary metadata is visible via /status
The resolver's `/status` endpoint SHALL include the path and version string of the currently connected browser binary so operators can verify the runtime from outside the VM. The metadata SHALL reflect the binary running inside the Chromium container, obtained via the CDP `Browser.getVersion` call against the connected Chromium. The endpoint moves with the resolver but its contract is unchanged from slice 4.

#### Scenario: Browser binary metadata is reported
- **WHEN** a GET request is made to `/status` on the resolver
- **AND** the resolver is connected to Chromium via CDP
- **THEN** the response includes `browser.binary.path` (the in-container path, typically `/usr/bin/chromium`)
- **AND** the response includes `browser.binary.version` (e.g., `"Chromium 130.0.6723.116"`) obtained from CDP `Browser.getVersion`

#### Scenario: Codec probe on connect logs a warning if AAC support regresses
- **WHEN** the resolver connects to Chromium via CDP
- **AND** `HTMLMediaElement.canPlayType('audio/mp4; codecs="mp4a.40.2"')` evaluated in a fresh page returns anything other than `"probably"`
- **THEN** the resolver logs a warning that the runtime's AAC support has regressed, including the canPlayType result
- **AND** the resolver continues to operate (does not exit)

### Requirement: Playback verbs as first-class endpoints
The service SHALL expose playback as intent-level verbs, so callers can start, pause, and stop BBC Sounds media without knowing page-specific ARIA labels.

#### Scenario: Play on a loaded BBC Sounds play page
- **WHEN** a BBC Sounds play page is loaded in the browser (live or on-demand)
- **AND** a POST request is made to `/playback/play`
- **THEN** the resolver responds with HTTP 404 because no `/playback/play` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked
- **AND** audio is started only through the mpv-backed `POST /play`, which resolves the content and spawns mpv without clicking the page's play control

#### Scenario: Pause while playing
- **WHEN** mpv playback state is `playing`
- **AND** a POST request is made to `/playback/pause`
- **THEN** the resolver responds with HTTP 404 because no `/playback/pause` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked
- **AND** pausing is done only through the mpv-backed `POST /pause`, which pauses mpv over its JSON IPC and responds with `state: "paused"`

#### Scenario: Stop on on-demand content
- **WHEN** on-demand content is playing or paused
- **AND** a POST request is made to `/playback/stop`
- **THEN** the resolver responds with HTTP 404 because no `/playback/stop` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked
- **AND** stopping is done only through the mpv-backed `POST /stop`, which stops and terminates mpv and responds with `state: "idle"`

#### Scenario: Stop on a live stream
- **WHEN** live radio is playing
- **AND** a POST request is made to `/playback/stop`
- **THEN** the resolver responds with HTTP 404 because no `/playback/stop` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked
- **AND** stopping is done only through the mpv-backed `POST /stop`, which stops and terminates mpv and responds with `state: "idle"`

#### Scenario: Stop when already paused
- **WHEN** playback is `paused` or already stopped
- **AND** a POST request is made to `/playback/stop`
- **THEN** the resolver responds with HTTP 404 because no `/playback/stop` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked
- **AND** stopping is done only through the mpv-backed `POST /stop`, which responds with HTTP 200 and `state: "idle"`

#### Scenario: Play on a page with no playback surface
- **WHEN** the browser is on any page, including a blank page or one with no BBC media player
- **AND** a POST request is made to `/playback/play`
- **THEN** the resolver responds with HTTP 404 because no `/playback/play` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked

#### Scenario: Pause or stop when no media element is present
- **WHEN** the browser is on any page, with or without an `<audio>` or `<video>` element
- **AND** a POST request is made to `/playback/pause` or `/playback/stop`
- **THEN** the resolver responds with HTTP 404 because no `/playback/pause` or `/playback/stop` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked

#### Scenario: Playback control not found on a page expected to have one
- **WHEN** a BBC Sounds page is loaded in the browser
- **AND** a POST request is made to `/playback/play`
- **THEN** the resolver responds with HTTP 404 because no `/playback/play` route is registered (the browser-playback surface was removed by `deepen-resolver-cascade`)
- **AND** no page interaction occurs: no control is located or clicked in the accessibility tree and no media element is read or seeked
- **AND** no `playback control not found` error or media-region snapshot is produced, because the resolver never looks for a play/pause control

### Requirement: Canonical playback-state shape
The service SHALL expose a single canonical representation of media playback state, derived from the resolver's mpv playback state (mpv JSON IPC events), usable both standalone (`GET /state`) and as part of broader status reporting.

#### Scenario: Query playback state while playing
- **WHEN** a GET request is made to `/state`
- **AND** mpv is playing content started through `POST /play`
- **THEN** the response includes `state: "playing"` plus `mediaTime` (seconds), `duration` (seconds, or null/absent for live) and `source` (the tier that resolved the content: `tier1`, `tier2` or `tier3`)
- **AND** a GET request to `/playback/state` responds with HTTP 404 because that route no longer exists

#### Scenario: State shape enumerates six values
- **WHEN** a GET request is made to `/state` under any condition
- **THEN** the `state` field is always one of: `playing`, `paused`, `stopped`, `loading`, `error`, `idle`
- **AND** `idle` is reported when no mpv playback session is running (including after `POST /stop`)
- **AND** `loading` is reported after mpv is spawned and before mpv reports that playback has started
- **AND** `error` is reported when playback fails, together with error detail
- **AND** `stopped` is reported when mpv reaches the end of the content
- **AND** the state is tracked from mpv IPC events, not derived from a browser media element

#### Scenario: State derivation uses mpv IPC events
- **WHEN** the service tracks playback state
- **THEN** it updates the canonical state from mpv JSON IPC property changes (`pause`, `idle-active`, `playback-time`, `duration`, `eof-reached`, `media-title`) on the resolver's mpv child process
- **AND** it does not walk the browser page's shadow roots or read any `<audio>`/`<video>` element

#### Scenario: Playback state has one canonical source
- **WHEN** a developer or caller needs playback state
- **THEN** they obtain it via `GET /state` or the `playback` field on `/status`, both of which report the resolver's mpv-backed state
- **AND** do not need to write custom `/evaluate` scripts to inspect a browser media element

### Requirement: Status endpoint includes playback
The `/status` endpoint SHALL include the canonical playback-state object so a single call can report service, browser, and playback health together.

#### Scenario: Status with active playback
- **WHEN** a GET request is made to `/status`
- **AND** mpv is playing content started through `POST /play`
- **THEN** the response includes a `playback` field carrying the same mpv-backed playback state (`state`, `mediaTime`, `duration`, `source`, `title`) that `GET /state` reports
- **AND** the existing `/status` fields `session` and `page` are unchanged

#### Scenario: Status when no media is present
- **WHEN** a GET request is made to `/status`
- **AND** the browser is on a page with no media element (e.g., the BBC Sounds home page)
- **THEN** the `playback` field is present with `state: "idle"`

### Requirement: Playback is controlled exclusively through `/playback/*`
Callers SHALL use the mpv-backed `POST /play`, `POST /pause`, `POST /unpause`, `POST /stop` and `GET /state` endpoints to start, pause, resume, stop and query BBC Sounds playback (the `/playback/*` endpoints are not registered), and SHALL NOT drive playback by posting to `/action` with BBC play/pause accessible names. The generic `/action` endpoint remains available for non-playback interactions (e.g., clicking a search-result card), but is not the contract for playback.

#### Scenario: Playback via the dedicated verbs
- **WHEN** a caller needs to pause, resume, or stop BBC Sounds playback
- **THEN** it posts to the mpv-backed `/pause`, `/unpause`, or `/stop` endpoints (playback is started with `POST /play`)
- **AND** receives a playback-state object `{ state, title, started_at }` in the response
- **AND** the legacy browser-playback endpoints `/playback/play`, `/playback/pause`, `/playback/stop` and `/playback/state` are not registered and answer 404

#### Scenario: `/action` is used for non-playback clicks
- **WHEN** a caller needs to click an element that is not a media play/pause/stop control (for example, a search-result link)
- **THEN** it posts to `/action` with the element's ARIA role and name
- **AND** the service behaves as described in the "Perform an action by ARIA role and name" requirement

