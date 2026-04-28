# VM Requirements

Everything needed to rebuild the VM from scratch.

The canonical laptop-hosted validation path is now a Lima-managed Debian arm64 VM.
For the audio-capable path, use Lima `qemu`, not `vz`: the default Debian guest
under `vz` exposes no `/dev/snd`, while the qemu path exposes an HDA controller
that becomes usable once the guest boots the full `linux-image-arm64` kernel
instead of the Debian cloud kernel.

## Base system

### Current laptop path

- **Lima VM** on the MacBook laptop
- **Debian 13 / trixie** (arm64)
- **VM driver:** `qemu` for the audio-capable path
- Allocate at least 4 CPUs, 4GiB RAM, 100GiB disk for the current bootstrap defaults
- Host-to-guest bootstrap uses `limactl shell` / `limactl copy`; steady-state deploys stay on SSH semantics through the existing deploy helpers

For repeat rebuilds from the laptop, prefer the host-side wrapper script:

```bash
VM_TYPE=qemu ./deploy/vm/bootstrap_lima_vm.py
```

It launches or reuses the Lima guest, runs `deploy/vm/setup.sh` inside the
guest, seeds the guest-side `.env`, builds and transfers `resolver`, and then
runs `deploy/vm/smoke_test.py` against the loopback-forwarded guest service.
On qemu guests it also needs the full Debian `linux-image-arm64` kernel rather
than `linux-image-cloud-arm64`; the setup/bootstrap flow now enforces that
contract so ALSA devices appear under `/dev/snd`.

Override defaults with env vars such as `INSTANCE_NAME`, `VM_CPUS`,
`VM_MEMORY_GIB`, `VM_DISK_GIB`, `VM_DEPLOY_PATH`, `LOCAL_SSH_PUBLIC_KEY_PATH`,
`WRITE_LOCAL_ENV=0`, `RUN_SMOKE_TEST=0`, `VM_TYPE=qemu`, or
`LIMA_AUDIO_DEVICE=coreaudio`.

Before the first live bootstrap on a fresh guest, add a real `NORDVPN_ACCESS_TOKEN`
to `resolver/.env` if you want the scripts to install the NordVPN CLI, log in,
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
# The canonical Lima Debian guest uses the normal /usr/bin/chromium packaging.
sudo apt-get install -y chromium
# Verify: /usr/bin/chromium --version

# Xvfb — virtual framebuffer for running headed Chromium without a display
sudo apt-get install -y xvfb

# qemu audio-capable guest path — required so snd_hda_intel and ALSA userspace exist
sudo apt-get install -y linux-image-arm64 alsa-utils
```

Leave `CHROMIUM_BINARY` unset on the canonical Debian path if `/usr/bin/chromium` exists.

## VPN

- **NordVPN** client installed and logged in
- Connected to a **UK server** (`nordvpn connect uk`)
- **LAN discovery enabled** before connecting: `nordvpn set lan-discovery enable`
  (without this, SSH/LAN access is lost after VPN connects)

On the canonical Lima Debian guest, `deploy/vm/setup.sh` installs the NordVPN
Linux client automatically if it is missing. The access token in `resolver/.env`
is still required for the first non-interactive login.

## Runtime contract

The resolver is a **singleton on the VM** — the systemd unit's `ExecStartPre`
cleanup step (`pkill -9 -f 'node.*index.js'`, `/usr/bin/chromium`, `headless_shell`)
assumes exactly one running instance. Do not start a second resolver process on
the same VM (e.g., via `nohup node index.js`) while the unit is active; it will
be killed on the next restart.

The service **fails fast at startup** if the configured `CHROMIUM_BINARY` (or the
default `/usr/bin/chromium`) is missing or not executable. This is intentional —
the error appears immediately in `journalctl -u resolver` and the service does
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
Chromium, and the current Lima laptop path keeps that same packaging model:
use a host-provided Chromium binary with codecs and a normal desktop
fingerprint, not Playwright's bundled runtime.

| Runtime | Codecs | `webdriver` | UA |
|---|---|---|---|
| `/usr/bin/chromium` (Debian/Lima canonical path) | AAC + H.264 + HLS validated | `false` | `Chrome/147.x` |
| Playwright's bundled `chromium` / `headless_shell` | none of them | `true` | `HeadlessChrome/147.x` |
| Google Chrome stable | (N/A — not shipped for Linux arm64) | | |

The resolver launches it with:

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

These live in `/home/<user>/resolver/.env` on the VM:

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
| 3000 | resolver HTTP API | Mac Studio (LAN) |
| 9222 | Chrome DevTools Protocol (CDP) | Mac Studio (via SSH tunnel) |

CDP binds to `0.0.0.0` but may be firewalled. For development access:
```bash
ssh -L 9222:127.0.0.1:9222 user@vm-ip
```

## Systemd service

The service is managed via systemd (`resolver.service`). It:
1. Enables NordVPN LAN discovery
2. Connects to a UK VPN server if not already connected
3. Runs the Node service under Xvfb

```bash
sudo systemctl start resolver
sudo systemctl stop resolver
sudo systemctl restart resolver
journalctl -u resolver -f   # view logs
```

## Provisioning from scratch

1. Create the laptop VM with Lima qemu:

   ```bash
  VM_TYPE=qemu ./deploy/vm/bootstrap_lima_vm.py
   ```

2. Confirm the guest is on the full arm64 kernel when using qemu:

  ```bash
  limactl shell radiobox-vm -- uname -r
  limactl shell radiobox-vm -- sudo modinfo snd_hda_intel | head
  limactl shell radiobox-vm -- sudo aplay -l
  ```

  Expected: a non-`cloud-arm64` kernel plus an ALSA playback device.

3. Edit `/home/<user>/resolver/.env` with BBC ID credentials if they are not already present.
4. From the laptop: `npm run deploy` in `resolver/`.
5. On the VM: `sudo systemctl start resolver`
6. Verify: `curl http://<guest-ip>:3000/status`

## Known quirks

- **NordVPN server choice matters**: some UK server IPs are partially blocked by
  the BBC. If a station stops working, try `nordvpn connect uk` to switch servers.
- **Lima qemu needs the full kernel for audio**: the default Debian cloud kernel
  does not ship `snd_hda_intel`, so a qemu guest can expose an HDA controller
  and still have no `/dev/snd`. The bootstrap/setup path now installs and boots
  `linux-image-arm64` to close that gap.
- **MediaSelector API requires browser cookies**: direct API calls (curl, reqwest)
  get `selectionunavailable` even from a UK IP. The browser session provides the
  necessary auth context.
- **SMP error overlay**: switching stations rapidly in the same browser session
  can trigger an error overlay in the BBC SMP player. Navigating fresh to the
  station URL clears it.
