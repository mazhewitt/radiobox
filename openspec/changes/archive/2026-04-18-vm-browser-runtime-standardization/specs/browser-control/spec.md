## ADDED Requirements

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
