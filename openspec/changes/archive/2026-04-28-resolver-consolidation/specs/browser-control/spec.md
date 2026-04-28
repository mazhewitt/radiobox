## MODIFIED Requirements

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
- **THEN** the resolver retries the CDP connection internally with bounded back-off totalling at most 30 seconds
- **AND** succeeds without exiting if Chromium becomes reachable within that window

#### Scenario: CDP disconnect causes the resolver to recover in-process
- **WHEN** the CDP connection between the resolver and Chromium is lost (e.g. Chromium container restarts, Gluetun cycle cascades a SIGTERM)
- **THEN** the resolver's in-process CDP recovery (the slice-4 `scheduleBrowserRecovery()` mechanism) reconnects without exiting the resolver process
- **AND** subsequent Tier 3 calls succeed once the new Chromium is reachable

#### Scenario: Resolver restart leaves Chromium running
- **WHEN** an operator runs `sudo systemctl restart radiobox-resolver.service`
- **THEN** the Chromium container continues running uninterrupted
- **AND** the new resolver instance reconnects to the existing Chromium browser context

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
The orchestrator SHALL delegate Tier 3 browser automation entirely to the resolver via the `content-resolution-service` capability's `POST /resolve` endpoint. The orchestrator SHALL NOT call `/navigate`, `/action`, `/snapshot`, `/playback/*`, `/resolve/on-demand`, or `/evaluate` directly. Those endpoints remain available on the resolver for resolver-internal use, debug tooling, and tests, but they are no longer the contract any external caller depends on.

#### Scenario: Orchestrator's Tier 3 entry is `POST /resolve`
- **WHEN** the orchestrator receives an MCP tool call that requires Tier 3 (e.g. `play_programme`, `search_bbc_sounds`)
- **THEN** the orchestrator's only call against the resolver is `POST /resolve` (or `POST /search` for the search-only case)
- **AND** the orchestrator does NOT issue `/navigate`, `/action`, `/snapshot`, `/playback/play`, `/playback/pause`, `/playback/stop`, `/playback/state`, or `/resolve/on-demand`

#### Scenario: Resolver-internal use of the a11y-tree primitives is preserved
- **WHEN** the resolver's own Tier 3 implementation needs to navigate, snapshot, click, or query playback state to do its job
- **THEN** it MAY use the existing `/navigate`, `/action`, `/snapshot`, `/playback/*`, and `/evaluate` handlers via in-process function calls (no self-HTTP)
- **AND** those handlers SHALL continue to behave per the slice-3/4 specs for the primitives themselves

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

## REMOVED Requirements

### Requirement: Resolve on-demand programme metadata for orchestrator playback

**Reason**: `/resolve/on-demand` was the slice-3 entry point the orchestrator used to obtain a programme VPID before issuing a separate MediaSelector call. Slice 6 collapses both steps into the resolver's `POST /resolve` for the on-demand kind, which performs the metadata lookup and the MediaSelector call together. The `/resolve/on-demand` endpoint becomes resolver-internal — orchestrator-facing on-demand resolution lives entirely under the new `content-resolution-service` capability.

**Migration**: Orchestrator-side callers move from `GET /resolve/on-demand?query=...` to `POST /resolve { kind: "on_demand", name: "..." }`. The resolver MAY keep the old endpoint internally for debugging/testing but it is no longer documented as part of the orchestrator-facing contract.

### Requirement: Orchestrator validates infrastructure health before browser automation

**Reason**: The pre-flight `/health` check that gated orchestrator-side Tier 3 delegation is no longer the right place for the gate — the resolver lives inside the VPN namespace and can introspect VPN/browser readiness directly. Surfacing readiness as a typed error response from `/resolve` is cheaper and more accurate than a separate HTTP round-trip.

**Migration**: Orchestrator-side `tier3_browser::check_vm_health` and the `vpn && browser`-gated dispatch are deleted. The resolver returns HTTP 503 with `error.kind: "vpn_unavailable"` or `"browser_unavailable"` when the gates are not met; the orchestrator maps those to the corresponding MCP envelope errors. The `browser-control` capability's `/health` endpoint stays as an operator-facing diagnostic but is no longer an orchestrator dispatch precondition.
