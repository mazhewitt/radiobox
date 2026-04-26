# VM Requirements

Everything needed to rebuild the VM from scratch.

The current laptop-hosted validation path is a Multipass-managed Ubuntu 24.04 VM.
The older Mac Studio reference host was a UTM-managed Debian arm64 VM. Keep both
in mind: Ubuntu is the path we can create quickly on the laptop, while the prior
browser-runtime validation evidence was collected on Debian.

## Base system

### Current laptop path

- **Multipass VM** on the MacBook laptop
- **Ubuntu 24.04 LTS** (aarch64)
- Allocate at least 2 CPUs, 4GB RAM, 20GB disk
- Default Multipass networking is sufficient for host to guest access; use `multipass info <name>` to discover the guest IP when HTTP access is needed
- Host to guest control is available immediately via `multipass shell`, `multipass exec`, and `multipass transfer`

Suggested launch command:

```bash
multipass launch 24.04 --name radiobox-vm --cpus 2 --disk 20G --memory 4G --timeout 600
```

For repeat rebuilds from the laptop, prefer the host-side wrapper script:

```bash
./deploy/vm/bootstrap_multipass_vm.py
```

It launches or reuses the Multipass guest, runs `deploy/vm/setup.sh` inside the
guest, seeds the guest-side `.env`, builds and transfers `vm-service`, and then
runs `deploy/vm/smoke_test.py` against the guest IP. It also creates a guest
user matching the local macOS username, authorizes the local public SSH key,
adds the guest host key to `~/.ssh/known_hosts`, verifies batch-mode SSH, and
then flips `vm-service/.env` to `VM_PROVIDER=ssh` for later direct deploys.
Override defaults with env vars such as `INSTANCE_NAME`, `VM_CPUS`,
`VM_MEMORY`, `VM_DISK`, `VM_DEPLOY_PATH`, `LOCAL_SSH_PUBLIC_KEY_PATH`,
`WRITE_LOCAL_ENV=0`, or `RUN_SMOKE_TEST=0`.

Before the first live bootstrap on a fresh guest, add a real `NORDVPN_ACCESS_TOKEN`
to `vm-service/.env` if you want the scripts to install the NordVPN CLI, log in,
and connect automatically.
Add real `BBC_ID_EMAIL` / `BBC_ID_PASSWORD` before the first BBC login flow.

### Legacy reference host

- **UTM VM** on Mac Studio (Apple Virtualization.framework)
- **Debian ARM** (bookworm/trixie, aarch64)
- Allocate at least 2GB RAM, 16GB disk
- Network: bridged or shared, must be reachable from the host LAN

## System packages

```bash
# Node 20+
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
sudo apt-get install -y nodejs

# Playwright's Chromium dependencies (fonts, libs, etc)
sudo npx playwright install-deps chromium

# System Chromium — REQUIRED for Tier 3 playback.
# Ubuntu 24.04 Multipass exposes this through the snap-backed chromium-browser
# transitional package and the executable normally lands at /snap/bin/chromium.
sudo apt-get install -y chromium-browser
# Verify: /snap/bin/chromium --version

# Debian arm64 reference host keeps the older /usr/bin/chromium packaging.
sudo apt-get install -y chromium
# Verify: /usr/bin/chromium --version

# Xvfb — virtual framebuffer for running headed Chromium without a display
sudo apt-get install -y xvfb

# mpv — for Tier 1/2 stream playback
sudo apt-get install -y mpv

# PulseAudio/PipeWire — for audio output
# Verify with: pactl info
```

Set `CHROMIUM_BINARY=/snap/chromium/current/usr/lib/chromium-browser/chrome` in the VM-side `.env` when using Ubuntu 24.04 Multipass. The snap wrapper at `/snap/bin/chromium` reports a version in an interactive shell, but under the `vm-service` systemd unit it fails with `/system.slice/vm-service.service is not a snap cgroup for tag snap.chromium.chromium`. Leave `CHROMIUM_BINARY` unset on Debian if `/usr/bin/chromium` exists.

## VPN

- **NordVPN** client installed and logged in
- Connected to a **UK server** (`nordvpn connect uk`)
- **LAN discovery enabled** before connecting: `nordvpn set lan-discovery enable`
  (without this, SSH/LAN access is lost after VPN connects)

On Ubuntu 24.04 Multipass, `deploy/vm/setup.sh` now installs the NordVPN Linux
client automatically if it is missing. The access token in `vm-service/.env`
is still required for the first non-interactive login.

## Runtime contract

The vm-service is a **singleton on the VM** — the systemd unit's `ExecStartPre`
cleanup step (`pkill -9 -f 'node.*index.js'`, `/usr/bin/chromium`, `headless_shell`)
assumes exactly one running instance. Do not start a second vm-service process on
the same VM (e.g., via `nohup node index.js`) while the unit is active; it will
be killed on the next restart.

The service **fails fast at startup** if the configured `CHROMIUM_BINARY` (or the
default `/usr/bin/chromium`) is missing or not executable. This is intentional —
the error appears immediately in `journalctl -u vm-service` and the service does
not bind port 3000. Install the binary, set `CHROMIUM_BINARY` correctly, and
restart; do not attempt a bundled-Chromium fallback.

The `/status` endpoint exposes the active binary path and version:

```json
{
  "browser": {
    "state": "ready",
    "binary": { "path": "/usr/bin/chromium", "version": "Chromium 147.0.7727.55" }
  }
}
```

This allows the Mac Studio orchestrator to detect runtime drift (e.g., after an
`apt upgrade`) without SSH access to the VM.

## Why system Chromium instead of Playwright's bundled Chromium

Tier 3 browser playback on the VM requires a runtime that satisfies **both**:

1. **Proprietary codec support** — BBC live HLS streams use AAC-LC (`mp4a.40.2`)
   audio and H.264 video. A runtime without these codecs produces
   `readyState: 0`, `networkState: 3`, `MediaError.code: 4`
   (MEDIA_ERR_SRC_NOT_SUPPORTED) on BBC live pages, even behind the UK VPN.
2. **Normal browser fingerprint** — Playwright's bundled builds report
   `HeadlessChrome` in the UA and set `navigator.webdriver = true` regardless
   of `headless: false`. BBC detects this and blocks playback on some
   stations.

The earlier end-to-end validation evidence was collected on Debian 13 system
Chromium. The laptop-hosted Ubuntu 24.04 Multipass path changes the packaging
model, not the requirement: use a host-provided Chromium binary with codecs and
a normal desktop fingerprint, not Playwright's bundled runtime.

| Runtime | Codecs | `webdriver` | UA |
|---|---|---|---|
| `/usr/bin/chromium` (Debian reference host) | AAC + H.264 + HLS validated | `false` | `Chrome/147.x` |
| `/snap/chromium/current/usr/lib/chromium-browser/chrome` (Ubuntu 24.04 Multipass) | wrapper-free path validated under systemd on 2026-04-23; codec/fingerprint validation still required | unknown | unknown |
| Playwright's bundled `chromium` / `headless_shell` | none of them | `true` | `HeadlessChrome/147.x` |
| Google Chrome stable | (N/A — not shipped for Linux arm64) | | |

The vm-service launches it with:

```
executablePath: process.env.CHROMIUM_BINARY ?? '/usr/bin/chromium'
headless: false  (Xvfb provides the display)
```

This runtime decision is fixed for Phase 2 and was validated end-to-end against
BBC Sounds live radio on 2026-04-18. See
`openspec/changes/archive/vm-browser-codec-spike/design.md` for the full
diagnostic evidence.

## Why Xvfb

Chromium must run in headed mode (not headless) to avoid bot detection and to
produce audio output via PulseAudio. Xvfb provides a virtual X11 display so
headed Chromium can run on a VM with no physical monitor.

The systemd service wraps the Node process with:
```
xvfb-run --auto-servernum --server-args="-screen 0 1280x720x24" node index.js
```

## Credentials and secrets (not in repo)

These live in `/home/<user>/vm-service/.env` on the VM:

```
BBC_ID_EMAIL=<your BBC ID email>
BBC_ID_PASSWORD=<your BBC ID password>
STORAGE_STATE_PATH=bbc-storage-state.json
PORT=3000
HOST=0.0.0.0
CDP_PORT=9222
```

The storage state file (`bbc-storage-state.json`) is saved by the service after
BBC ID login. It persists session cookies across restarts.

## Network ports

| Port | Purpose | Accessible from |
|------|---------|-----------------|
| 3000 | vm-service HTTP API | Mac Studio (LAN) |
| 9222 | Chrome DevTools Protocol (CDP) | Mac Studio (via SSH tunnel) |

CDP binds to `0.0.0.0` but may be firewalled. For development access:
```bash
ssh -L 9222:127.0.0.1:9222 user@vm-ip
```

## Systemd service

The service is managed via systemd (`vm-service.service`). It:
1. Enables NordVPN LAN discovery
2. Connects to a UK VPN server if not already connected
3. Runs the Node service under Xvfb

```bash
sudo systemctl start vm-service
sudo systemctl stop vm-service
sudo systemctl restart vm-service
journalctl -u vm-service -f   # view logs
```

## Provisioning from scratch

1. Create the laptop VM with Multipass:

   ```bash
   multipass launch 24.04 --name radiobox-vm --cpus 2 --disk 20G --memory 4G --timeout 600
   ```

2. Copy and run `deploy/vm/setup.sh` inside the guest:

   ```bash
   multipass transfer deploy/vm/setup.sh radiobox-vm:/home/ubuntu/setup.sh
   multipass exec radiobox-vm -- bash /home/ubuntu/setup.sh
   ```

  Or use the single wrapper instead:

  ```bash
  ./deploy/vm/bootstrap_multipass_vm.py
  ```

3. Edit `/home/<user>/vm-service/.env` with BBC ID credentials and ensure `CHROMIUM_BINARY` is set correctly (`/snap/chromium/current/usr/lib/chromium-browser/chrome` on Ubuntu 24.04 Multipass)
4. From the laptop: `npm run deploy` (in `vm-service/`) if plain SSH/rsync is configured for the guest; otherwise use `multipass transfer` / `multipass exec` as the host-guest path until the deploy script is adapted
5. On the VM: `sudo systemctl start vm-service`
6. Verify: `curl http://<guest-ip>:3000/status`

## Known quirks

- **NordVPN server choice matters**: some UK server IPs are partially blocked by
  the BBC. If a station stops working, try `nordvpn connect uk` to switch servers.
- **Multipass host access differs from the older VM flow**: `multipass exec` and
  `multipass transfer` work immediately, while plain `ssh ubuntu@<guest-ip>` may
  need host-key acceptance and explicit key/bootstrap work before `deploy_vm.py`
  can use the same SSH/rsync path as the older Mac Studio VM. The host alias
  `linux` is not guaranteed on the laptop path; prefer the IP from `multipass info`
  or the `VM_SERVICE_URL` written by `bootstrap_multipass_vm.py`.
- **Snap Chromium wrapper is not systemd-safe on Ubuntu 24.04 Multipass**:
  `vm-service` must use `/snap/chromium/current/usr/lib/chromium-browser/chrome`
  rather than `/snap/bin/chromium` or browser startup will fail before port 3000
  binds.
- **MediaSelector API requires browser cookies**: direct API calls (curl, reqwest)
  get `selectionunavailable` even from a UK IP. The browser session provides the
  necessary auth context.
- **SMP error overlay**: switching stations rapidly in the same browser session
  can trigger an error overlay in the BBC SMP player. Navigating fresh to the
  station URL clears it.
