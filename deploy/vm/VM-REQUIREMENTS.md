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

# System Chromium — REQUIRED for Tier 3 playback.
# The Debian arm64 package ships with proprietary codecs (AAC-LC, H.264, HLS),
# which Tier 3 needs to decode BBC live streams. See "Why system Chromium" below.
sudo apt-get install -y chromium
# Verify: /usr/bin/chromium --version
#   → Chromium 147.0.7727.55 (or later) on Debian 13 trixie arm64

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

## Runtime contract

The vm-service is a **singleton on the VM** — the systemd unit's `ExecStartPre`
cleanup step (`pkill -9 -f 'node.*index.js'`, `/usr/bin/chromium`, `headless_shell`)
assumes exactly one running instance. Do not start a second vm-service process on
the same VM (e.g., via `nohup node index.js`) while the unit is active; it will
be killed on the next restart.

The service **fails fast at startup** if `/usr/bin/chromium` is missing or not
executable. This is intentional — the error appears immediately in
`journalctl -u vm-service` and the service does not bind port 3000. Install the
binary and restart; do not attempt a bundled-Chromium fallback.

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

Debian 13 (trixie) system Chromium on arm64 is the only runtime that meets
both constraints on this VM:

| Runtime | Codecs | `webdriver` | UA |
|---|---|---|---|
| `/usr/bin/chromium` (Debian `chromium` 147+) | AAC + H.264 + HLS | `false` | `Chrome/147.x` |
| Playwright's bundled `chromium` / `headless_shell` | none of them | `true` | `HeadlessChrome/147.x` |
| Google Chrome stable | (N/A — not shipped for Linux arm64) | | |

The vm-service launches it with:

```
executablePath: '/usr/bin/chromium'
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
