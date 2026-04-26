## ADDED Requirements

### Requirement: Chromium process runs in the `bbc` network namespace
The Chromium browser process driving Tier 3 SHALL run inside the `bbc` network namespace (the namespace owned by the Gluetun container). Chromium SHALL have no LAN reachability and SHALL egress only via the Gluetun-terminated NordVPN UK tunnel. The Fastify HTTP server SHALL continue to run in root netns and continue to bind its existing LAN port; the laptop orchestrator's view of vm-service SHALL be unchanged.

#### Scenario: Chromium PID is in `bbc`
- **WHEN** Chromium is running on the guest
- **AND** an operator runs `ip netns identify $(pgrep -f /usr/bin/chromium)`
- **THEN** the reported namespace is `bbc`

#### Scenario: Fastify is reachable on the LAN at the existing port
- **WHEN** Fastify is running on the guest
- **AND** the laptop makes an HTTP GET to `/health` against the guest's existing LAN endpoint
- **THEN** the request succeeds with the expected response shape
- **AND** no operator-side configuration change relative to slice 2 was required

#### Scenario: Chromium has no LAN reachability
- **WHEN** Chromium attempts to reach an address on the host's LAN (e.g. via a navigation triggered through CDP)
- **THEN** the request fails (no route from `bbc` to LAN)

## MODIFIED Requirements

### Requirement: Manage browser lifecycle
The service SHALL manage a single persistent Chromium instance running in the `bbc` network namespace, connected to from the root-netns Fastify process via CDP. Chromium and Fastify SHALL run as independent systemd units; Chromium SHALL NOT be a process-tree child of Fastify.

#### Scenario: Fastify connects to a pre-existing Chromium at startup
- **WHEN** the vm-service Fastify unit starts
- **AND** the Chromium-in-bbc unit is already active and CDP is reachable at `http://127.0.0.1:9222`
- **THEN** Fastify connects to the running Chromium via Playwright's `chromium.connectOverCDP(...)` and is ready to accept commands
- **AND** Fastify does NOT launch a Chromium child process

#### Scenario: Fastify retries CDP connection while Chromium is still booting
- **WHEN** the Fastify unit starts
- **AND** the Chromium unit is starting but CDP is not yet bound
- **THEN** Fastify retries the CDP connection internally with bounded back-off totalling at most 30 seconds
- **AND** succeeds without exiting if Chromium becomes reachable within that window

#### Scenario: CDP disconnect causes Fastify to exit and be restarted by systemd
- **WHEN** the CDP connection between Fastify and Chromium is lost (e.g. Chromium crashes, Gluetun cycle cascades a SIGTERM)
- **THEN** Fastify exits non-zero
- **AND** systemd restarts the Fastify unit per its restart policy without permanently parking it as `failed` under realistic Gluetun cycle rates

#### Scenario: Fastify restart leaves Chromium running
- **WHEN** an operator runs `sudo systemctl restart vm-service`
- **THEN** the Chromium-in-bbc unit continues running uninterrupted
- **AND** the new Fastify instance reconnects to the existing Chromium browser context

### Requirement: VPN dependency
All browser requests to BBC Sounds domains SHALL egress via the Gluetun-terminated NordVPN UK tunnel that owns the `bbc` network namespace. Chromium SHALL have no network reachability to the host's LAN; if the Gluetun tunnel is down, Chromium SHALL fail closed (no fall-back to direct or non-VPN egress).

#### Scenario: Chromium egress is UK-routed
- **WHEN** Chromium is running in `bbc` and navigates to a geo-detection endpoint
- **THEN** the observed source IP geolocates to the UK
- **AND** the egress goes via Gluetun's WireGuard tunnel, not via any root-netns interface

#### Scenario: Gluetun is down — browser requests fail closed
- **WHEN** the Gluetun container is stopped
- **THEN** the BindsTo cascade also stops the Chromium unit
- **AND** subsequent vm-service requests targeting Chromium fail with a clear error
- **AND** no browser request leaks to direct (non-VPN) egress

### Requirement: Browser binary is deterministic and fail-fast
Chromium SHALL be launched from `/usr/bin/chromium` and SHALL NOT fall back to any other browser binary (including Playwright's bundled `chromium` or `headless_shell`). If the configured binary is missing or not executable when the Chromium-in-bbc systemd unit starts, that unit SHALL exit non-zero before binding the CDP port; the Fastify unit, which depends on CDP being reachable, SHALL therefore exit non-zero before binding its HTTP port.

#### Scenario: System Chromium is present and executable
- **WHEN** the Chromium unit starts
- **AND** `/usr/bin/chromium` exists and is executable
- **THEN** the unit launches Chromium from that path
- **AND** no Playwright-bundled Chromium binary is spawned in the process tree

#### Scenario: System Chromium is missing
- **WHEN** the Chromium unit starts
- **AND** `/usr/bin/chromium` does not exist (or is not executable)
- **THEN** the unit logs a clear error naming the missing binary path
- **AND** exits with a non-zero status before binding the CDP port
- **AND** does not attempt to fall back to Playwright's bundled Chromium
- **AND** the Fastify unit fails its CDP connection retry loop and exits non-zero before binding port 3000

#### Scenario: No bundled Chromium on disk
- **WHEN** the deploy/install scripts run
- **THEN** they do not invoke `playwright install chromium`
- **AND** the VM does not contain a Playwright-managed Chromium build under `~/.cache/ms-playwright/`

### Requirement: Restarts are deterministic and leave no orphan processes
Both the Fastify (root) and Chromium (bbc) systemd units SHALL guarantee that a restart of either unit leaves no stale processes from the prior instance holding the ports they bind. The Fastify unit owns port 3000 in root; the Chromium unit owns port 9222 inside `bbc` (exposed to root via Gluetun's port-map). Each unit's `ExecStartPre=` SHALL terminate orphans for its respective ports and surrounding helpers (Xvfb where applicable) before starting.

#### Scenario: Fastify restart after a clean stop
- **WHEN** an operator runs `sudo systemctl restart vm-service`
- **THEN** all child processes of the prior Fastify instance are terminated before the new instance starts
- **AND** the new instance binds port 3000 in root on the first attempt
- **AND** the Chromium unit is unaffected

#### Scenario: Chromium restart after a clean stop
- **WHEN** an operator runs `sudo systemctl restart radiobox-bbc-chromium`
- **THEN** the prior Chromium and Xvfb processes inside `bbc` are terminated before the new instance starts
- **AND** the new instance binds CDP on port 9222 inside `bbc` on the first attempt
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
The `/status` endpoint SHALL include the path and version string of the currently connected browser binary so that operators can verify the runtime from outside the VM. The metadata SHALL reflect the binary running inside `bbc`, obtained via the CDP `Browser.getVersion` call against the connected Chromium.

#### Scenario: Browser binary metadata is reported
- **WHEN** a GET request is made to `/status`
- **AND** Fastify is connected to Chromium via CDP
- **THEN** the response includes `browser.binary.path` set to `/usr/bin/chromium`
- **AND** the response includes `browser.binary.version` (e.g., `"Chromium 147.0.7727.55"`) obtained from CDP `Browser.getVersion`

#### Scenario: Codec probe on connect logs a warning if AAC support regresses
- **WHEN** Fastify connects to Chromium via CDP
- **AND** `HTMLMediaElement.canPlayType('audio/mp4; codecs="mp4a.40.2"')` evaluated in a fresh page returns anything other than `"probably"`
- **THEN** Fastify logs a warning that the runtime's AAC support has regressed, including the canPlayType result
- **AND** Fastify continues to operate (does not exit)
