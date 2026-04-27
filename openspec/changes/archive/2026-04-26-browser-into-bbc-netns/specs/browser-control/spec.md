## ADDED Requirements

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

## MODIFIED Requirements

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
