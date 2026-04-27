# vm-service

BBC Sounds browser-control service for Radiobox. Runs on the Linux VM, drives Playwright against a host-provided Chromium binary, and exposes an HTTP API the Rust orchestrator calls.

## Runtime notes

- Browser binary comes from `CHROMIUM_BINARY` when set; otherwise vm-service falls back to `/usr/bin/chromium`.
- Current known host paths are `/usr/bin/chromium` on Debian arm64 and `/snap/bin/chromium` on Ubuntu 24.04 Multipass.
- Browser launches with `headless: false` and is expected to run under the VM's display wrapper (for example `xvfb-run` via systemd).
- If the browser disconnects, vm-service exits and relies on systemd to restart the whole service (no in-process relaunch).

## HTTP endpoints

### Playback (preferred for media control)

- `POST /playback/play` — start playback on the loaded BBC Sounds page. Returns the canonical playback-state object.
- `POST /playback/pause` — pause playback. Returns the canonical playback-state object.
- `POST /playback/stop` — stop playback (pause + seek to 0 on on-demand; pause alone on live). Returns the canonical playback-state object.
- `GET /playback/state` — return the canonical playback-state object without changing anything.

The canonical playback-state object:

```json
{
  "state": "playing",           // one of: playing, paused, stopped, loading, error, idle
  "mediaTime": 12.3,            // seconds, optional
  "duration": 1800,             // seconds, null for live, optional
  "source": "https://...m3u8",  // currentSrc, optional
  "error": { "code": 4, "message": "DECODE_ERR" } // only when state === "error"
}
```

Error responses:

- `404 playback control not found for verb: <play|pause|stop>` — the page has a media element but no matching accessible button.
- `409 no media element present on the current page` — no `<audio>`/`<video>` anywhere (including shadow DOM). Navigate to a BBC Sounds play page first.

Callers MUST use `/playback/*` for media control — do not drive playback by posting to `/action` with BBC play/pause labels.

### Content Resolution

- `GET /resolve/on-demand?query=<query>` — Resolve an on-demand programme via browser-assisted search. Returns metadata required for media resolution.

Response shape:

```json
{
  "title": "Desert Island Discs",
  "id": "m0028y0m",
  "vpid": "m0028y0m",
  "url": "https://www.bbc.co.uk/sounds/play/m0028y0m"
}
```

Error responses:

- `404 No matching programme found for query: <query>` — search yielded no results.
- `502 <error message>` — infrastructure or browser failure.

Note: Requires VPN readiness to access BBC Sounds search results.

### Health (infrastructure readiness)

- `GET /health` — VPN + browser process readiness. Used by the orchestrator to gate Tier 2/3 delegation.

Response shape:

```json
{
  "vpn": {
    "connected": true,
    "detected_country": "GB",
    "last_check": "2026-04-19T10:30:00Z"
  },
  "browser": { "running": true }
}
```

On VPN check failure/timeout the shape degrades cleanly (still 200):

```json
{
  "vpn": { "connected": false, "detected_country": null, "last_check": "...", "reason": "check_timeout" },
  "browser": { "running": true }
}
```

On browser crash:

```json
{
  "vpn": { "connected": true, ... },
  "browser": { "running": false, "reason": "Browser process disconnected unexpectedly" }
}
```

Notes:
- VPN status is cached for up to 10 seconds; `nordvpn status` shells out with a 5-second timeout.
- `/health` always returns 200 — the payload carries the state; only transport/internal failures yield non-2xx.

### Status (application state)

- `GET /status` — session, current page, playback state. Returns 503 if the browser is unavailable.

Response shape:

```json
{
  "session": { "authenticated": true, "email": "user@example.com" },
  "page": { "url": "https://www.bbc.co.uk/sounds/play/live/bbc_radio_fourfm", "title": "Radio 4 - Listen Live - BBC Sounds" },
  "playback": { "state": "playing", "mediaTime": 12.3, "duration": null, "source": "blob:https://www.bbc.co.uk/..." }
}
```

If the playback probe throws, `playback` is `{ "state": "error", "error": "..." }` rather than silently reporting idle.

### Other endpoints

- `POST /navigate` — `{ url }` → navigate the browser.
- `POST /snapshot` — `{ selector? }` → ARIA snapshot (YAML).
- `POST /action` — `{ role, name }` → click by a11y role and name. For **non-playback** interactions only (e.g., clicking a search-result card).
- `POST /search` — `{ query }` → navigate to BBC Sounds search and return a results snapshot.
- `POST /evaluate` — `{ script }` → run JS in the page context (debugging).
- `POST /login` — trigger BBC ID login using `BBC_ID_EMAIL` / `BBC_ID_PASSWORD`.

## Environment variables

The service loads `.env` automatically via `dotenv`.

| Variable | Default | Required | Purpose |
|---|---|---|---|
| `PORT` | `3000` | No | HTTP listen port. |
| `HOST` | `0.0.0.0` | No | HTTP bind host. |
| `CDP_PORT` | `9222` | No | Chromium remote debugging port exposed by the VM browser process. |
| `CHROMIUM_BINARY` | `/usr/bin/chromium` | No | Override the Chromium executable path used by Playwright; set this to `/snap/bin/chromium` on Ubuntu 24.04 Multipass. |
| `NORDVPN_ACCESS_TOKEN` | _(unset)_ | For automated VPN login | Token used by `deploy/vm/deploy_vm.py` and the guest systemd unit to log NordVPN into a headless Linux guest before `nordvpn connect`. Add a real token before the first live bootstrap/deploy run that needs VPN automation. |
| `NORDVPN_CONNECT_GROUP` | `uk` | No | NordVPN target used by deploy/setup automation when bringing the guest VPN up. |
| `STORAGE_STATE_PATH` | `/app/bbc-storage-state.json` | No | Path to persisted Playwright storage state used for BBC login session restore. |
| `BBC_ID_EMAIL` | _(unset)_ | Only for login flows | BBC account email used by `POST /login` and automatic login-redirect recovery. |
| `BBC_ID_PASSWORD` | _(unset)_ | Only for login flows | BBC account password used by `POST /login` and automatic login-redirect recovery. |

Notes:

- `BBC_ID_EMAIL` and `BBC_ID_PASSWORD` are required only when calling `/login` or when auto-recovering from a BBC login redirect.
- If credentials are unset, auth state remains unauthenticated and protected content flows may fail until login is completed.

## Development

```
npm install
npm run dev          # watch mode
npm run test:unit    # unit tests (no browser, no network)
npm run build
```

Route-contract coverage for `GET /resolve/on-demand` lives in unit tests with mocked browser/resolver dependencies, so it runs without a VM, browser, or VPN.

Live resolver integration is opt-in and requires a running vm-service plus BBC-accessible browser environment:

```bash
RADIOBOX_LIVE_INTEGRATION=1 VM_SERVICE_URL=http://<vm-ip>:3000 npx vitest run tests/integration/resolver.integration.test.ts
```

## Deploying to the VM

The service runs on the Linux VM under systemd (unit `radiobox-vm-service.service`, generated from Quadlet source). The current laptop validation path is an Ubuntu 24.04 Multipass guest; the older Mac Studio reference host was a Debian arm64 VM. The VM's IP, user, and deploy path live in [`vm-service/.env`](.env.example) — never hard-coded in this doc or the deploy scripts.

First-time provisioning lives in [`deploy/satellite/setup.sh`](../deploy/satellite/setup.sh),
which installs Quadlet sources and starts `radiobox-gluetun.service`,
`radiobox-bbc-chromium.service`, and `radiobox-vm-service.service`.

### 1. Configure `.env`

Copy [`.env.example`](.env.example) to `.env` and fill in the VM connection block:

```bash
VM_PROVIDER=ssh
VM_INSTANCE_NAME=radiobox-vm
VM_HOST=<vm-ip>
VM_USER=<your-local-macos-username>
VM_DEPLOY_PATH=/home/<your-local-macos-username>/vm-service
VM_SERVICE_URL=http://<vm-ip>:3000
```

`.env` is gitignored. `BBC_ID_EMAIL` / `BBC_ID_PASSWORD` are only needed if you plan
to trigger `/login` from the laptop; otherwise they can stay on the VM-side `.env`
at `$VM_DEPLOY_PATH/.env`.

Set `CHROMIUM_BINARY=/snap/bin/chromium` when deploying to an Ubuntu 24.04 Multipass guest. Leave it unset on Debian if `/usr/bin/chromium` exists.

Add a real `NORDVPN_ACCESS_TOKEN` before the first live `./deploy/vm/bootstrap_multipass_vm.py` or `./deploy/vm/deploy_vm.py` run that needs the guest to authenticate NordVPN automatically. Add real `BBC_ID_EMAIL` / `BBC_ID_PASSWORD` before the first `/login` call or login-redirect recovery flow.

The bootstrap script discovers the guest IP automatically, writes it into `.env`, creates a guest user matching the current macOS username, authorizes the local SSH public key, and verifies `ssh -o BatchMode=yes "$VM_USER@$VM_HOST" true` before switching `VM_PROVIDER` to `ssh`.

For the inline shell examples below, export the values once so you don't need to
hard-code them:

```bash
set -a; source .env; set +a
```

### 2. Bring the VPN up on the VM

SSH in once and ensure NordVPN is connected to a UK server with LAN discovery on:

```bash
ssh "$VM_USER@$VM_HOST" 'nordvpn set lan-discovery enable && nordvpn connect uk && nordvpn status'
```

`lan-discovery enable` before `connect` is critical — without it your SSH session
drops as soon as the VPN comes up.

### 3. Deploy from the laptop

From `vm-service/`:

```bash
npm run deploy
```

[`deploy/vm/deploy_vm.py`](../deploy/vm/deploy_vm.py) reads `VM_HOST`, `VM_USER`, and
`VM_DEPLOY_PATH` from `.env` and will:

1. Select the guest transport from `.env` (`VM_PROVIDER=multipass` or `VM_PROVIDER=ssh`).
2. Sync the guest-side runtime `.env` so Chromium, BBC credentials, and NordVPN token settings are current.
3. Verify a supported Chromium binary is installed on the VM.
4. Build TypeScript locally (`tsc` → `dist/`).
5. Transfer `dist/`, `package.json`, and `package-lock.json` to `$VM_DEPLOY_PATH` using either `multipass transfer` or SSH-based copy.
6. `npm install --production --ignore-scripts` on the VM **only** if `package-lock.json` changed or `node_modules` is missing.
7. Re-assert NordVPN LAN discovery + UK connection, using `NORDVPN_ACCESS_TOKEN` if the guest needs headless login.
8. `sudo systemctl restart vm-service`.

The service restart requires passwordless `sudo systemctl` for your user on the VM
(set up in [`deploy/vm/setup.sh`](../deploy/vm/setup.sh)).

### 4. Verify the deploy

From the laptop (assumes `$VM_SERVICE_URL` and `$VM_USER@$VM_HOST` are exported
from `.env`):

```bash
# Smoke test: asserts /health shape and (optionally) VPN state.
EXPECT_VPN_CONNECTED=true ../deploy/vm/smoke_test.py

# Manual checks
curl -sS "$VM_SERVICE_URL/health" | jq
curl -sS "$VM_SERVICE_URL/status" | jq
```

Expected: `/health` returns `{ vpn.connected: true, vpn.detected_country: "GB", browser.running: true }`
and `/status` includes a loaded page plus Chromium 147+ binary info.

To tail server logs on the VM:

```bash
ssh "$VM_USER@$VM_HOST" 'journalctl -u vm-service -f'
```

### 5. One-time BBC ID login (per VM, persists across restarts)

```bash
curl -sS -X POST "$VM_SERVICE_URL/login"
```

This persists `bbc-storage-state.json` on the VM; subsequent deploys keep the
session (the rsync excludes that file).

## Testing against the deployed VM

Integration tests run against a live vm-service instance — they require UK VPN up
and `VM_SERVICE_URL` pointing at the VM.

```bash
# Full integration suite against the VM referenced in .env
npm run test:integration

# Against a locally-running dev instance (npm run dev)
npm run test:local
```

`npm run test:integration` picks up `VM_SERVICE_URL` from `.env` via `dotenv`. The
integration source is in [tests/integration/bbc-sounds.integration.test.ts](tests/integration/bbc-sounds.integration.test.ts).

For CDP-level browser debugging against the deployed VM, tunnel Chrome DevTools to
localhost and connect Playwright to `http://127.0.0.1:9222`:

```bash
ssh -L 9222:127.0.0.1:9222 "$VM_USER@$VM_HOST"
```
