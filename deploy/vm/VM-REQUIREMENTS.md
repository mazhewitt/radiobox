# VM Requirements

Everything needed to rebuild the VM from scratch.

## Base system

- **UTM VM** on Mac Studio (Apple Virtualization.framework)
- **Debian ARM** (bookworm/trixie, aarch64)
- Allocate at least 2GB RAM, 16GB disk
- Network: bridged or shared, must be reachable from Mac Studio LAN

## System packages

```bash
# Node 20+
curl -fsSL https://deb.nodesource.com/setup_20.x | sudo -E bash -
sudo apt-get install -y nodejs

# Playwright's Chromium dependencies (fonts, libs, etc)
sudo npx playwright install-deps chromium

# System Chromium (used instead of Playwright's bundled build — see below)
sudo apt-get install -y chromium

# Xvfb — virtual framebuffer for running headed Chromium without a display
sudo apt-get install -y xvfb

# mpv — for Tier 1/2 stream playback
sudo apt-get install -y mpv

# PulseAudio/PipeWire — for audio output (usually pre-installed on Debian desktop)
# Verify with: pactl info
```

## VPN

- **NordVPN** client installed and logged in
- Connected to a **UK server** (`nordvpn connect uk`)
- **LAN discovery enabled** before connecting: `nordvpn set lan-discovery enable`
  (without this, SSH/LAN access is lost after VPN connects)

## Why system Chromium instead of Playwright's bundled Chromium

Playwright ships its own Chromium build that reports `HeadlessChrome` in the
user agent, sets `navigator.webdriver = true`, and has zero plugins — regardless
of the `headless: false` setting. The BBC detects this and blocks playback for
some stations (Radio 2 fails, Radio 4 works — station-dependent).

System Chromium (`/usr/bin/chromium`) has a normal browser fingerprint. Combined
with Xvfb (virtual display) and `--disable-blink-features=AutomationControlled`,
it passes BBC's bot detection. The vm-service launches it with:

```
executablePath: '/usr/bin/chromium'
headless: false  (Xvfb provides the display)
```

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

1. Create the VM in UTM with Debian ARM
2. SSH in and run `deploy/vm/setup.sh`
3. Edit `/home/<user>/vm-service/.env` with BBC ID credentials
4. From the laptop: `npm run deploy` (in `vm-service/`)
5. On the VM: `sudo systemctl start vm-service`
6. Verify: `curl http://vm-ip:3000/status`

## Known quirks

- **NordVPN server choice matters**: some UK server IPs are partially blocked by
  the BBC. If a station stops working, try `nordvpn connect uk` to switch servers.
- **MediaSelector API requires browser cookies**: direct API calls (curl, reqwest)
  get `selectionunavailable` even from a UK IP. The browser session provides the
  necessary auth context.
- **SMP error overlay**: switching stations rapidly in the same browser session
  can trigger an error overlay in the BBC SMP player. Navigating fresh to the
  station URL clears it.
